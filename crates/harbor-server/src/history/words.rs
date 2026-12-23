//! The sentences of the audit log, a file for each area.
//!
//! `{name}` is a value of the line, from after the change or else from before it, and `{was.name}` is from before it.
//! `{person}`, `{with}`, `{subject}` and `{holder}` are names as they are today. A part in square brackets is left out when a value
//! in it is missing. `{thing}` is a record of the content system with its kind, such as "the price of All Clubs".
//! A filter after a bar says how a value is written.

mod access;
mod billing;
mod content;
mod data;
mod memberships;
mod people;
mod schedule;

use serde_json::Value;

/// The action, its tags, the sentence and what follows it. An action can end in `:state` for a sentence of its own.
pub type Row = (&'static str, &'static str, &'static str, &'static str);

/// What only those who may read the whole log see.
pub const RESERVED: &[&str] = &["health", "document", "staff", "key", "role", "signin", "look", "refused", "setting", "import", "export"];

pub fn all() -> impl Iterator<Item = &'static Row> {
    [access::ROWS, people::ROWS, memberships::ROWS, billing::ROWS, schedule::ROWS, content::ROWS, data::ROWS].into_iter().flatten()
}

/// Which permission opens the lines of each area, for someone who may not read the whole log.
pub fn areas() -> [(&'static str, Vec<&'static str>); 5] {
    let of = |rows: &[Row]| {
        let mut all: Vec<&str> = rows.iter().filter(|r| !r.1.split(' ').any(|t| RESERVED.contains(&t))).map(|r| r.0.split(':').next().unwrap_or(r.0)).collect();
        all.dedup();
        all
    };
    [
        ("people.read", of(people::ROWS)),
        ("memberships.read", of(memberships::ROWS)),
        ("billing.read", of(billing::ROWS)),
        ("schedule.read", of(schedule::ROWS)),
        ("content.read", of(content::ROWS)),
    ]
}

fn named(row: &Row) -> &'static str {
    row.0.split(':').next().unwrap_or(row.0)
}

pub fn row(action: &str, state: Option<&str>) -> Option<&'static Row> {
    let own = state.and_then(|s| all().find(|r| r.0.split_once(':').is_some_and(|(a, of)| a == action && of == s)));
    own.or_else(|| all().find(|r| r.0 == action))
}

/// Something is different after it. Reading leaves things as they are, and so does signing in or out.
fn alters(row: &Row) -> bool {
    !row.1.split(' ').any(|t| t == "look") && !["session.started", "session.ended", "session.proved_again"].contains(&row.0)
}

/// The actions that have all of these tags. `change` is every action that changed something or was refused.
pub fn tagged(tags: &[&str]) -> Vec<&'static str> {
    let mut found: Vec<&str> =
        all().filter(|r| tags.iter().all(|t| if *t == "change" { alters(r) } else { r.1.split(' ').any(|o| o == *t) })).map(named).collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// What can be asked for, and what it is called on a list of choices.
pub const TOPICS: &[(&str, &str)] = &[
    ("change", "Changes only"),
    ("membership", "Memberships"),
    ("membership sell", "Memberships sold"),
    ("membership cancel", "Memberships cancelled"),
    ("membership freeze", "Memberships frozen"),
    ("price", "Prices"),
    ("payment", "Payments"),
    ("refund", "Refunds"),
    ("invoice", "Bills"),
    ("credit", "Credit"),
    ("debt", "Debts"),
    ("run", "Monthly billing"),
    ("booking", "Bookings"),
    ("booking cancel", "Bookings cancelled"),
    ("class", "Classes and the schedule"),
    ("class cancel", "Classes cancelled"),
    ("person", "Members' details"),
    ("household", "Households"),
    ("rights", "Rights for someone else"),
    ("block", "Blocks"),
    ("note", "Notes"),
    ("company", "Companies"),
    ("content", "What you sell and say"),
    ("content publish", "Published"),
    ("access", "Access"),
    ("access give", "Access given"),
    ("access take", "Access taken away"),
    ("signin", "Signing in"),
    ("key", "API keys"),
    ("look", "Looked at or taken out"),
    ("refused", "Refused"),
    ("setting", "Settings"),
    ("import", "Data moved in"),
    ("switch", "Switching to Harbor"),
    ("cancel", "Anything cancelled"),
];

/// What a filter is called, such as "Memberships cancelled".
pub fn topic(what: &str) -> String {
    if let Some(known) = TOPICS.iter().find(|t| t.0 == what) {
        return known.1.into();
    }
    what.replace(' ', ", ")
}

/// What a sentence is filled with.
pub struct Told<'a> {
    pub before: &'a Value,
    pub after: &'a Value,
    pub person: Option<&'a str>,
    pub with: Option<&'a str>,
    pub subject: Option<&'a str>,
    /// Whose membership it is about.
    pub holder: Option<&'a str>,
}

pub struct Said {
    pub title: String,
    pub details: Vec<String>,
}

pub fn say(action: &str, told: &Told) -> Said {
    let state = ["state", "change", "action", "what", "about"].iter().find_map(|k| told.after[k].as_str());
    let Some(row) = row(action, state) else {
        return Said { title: action.replace(['.', '_'], " "), details: vec![] };
    };
    let details = fill(row.3, told).split(" | ").map(str::trim).filter(|d| !d.is_empty()).map(Into::into).collect();
    Said { title: fill(row.2, told), details }
}

fn fill(text: &str, told: &Told) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('[') {
        let (inside, after) = after.split_once(']').unwrap_or((after, ""));
        out.push_str(&plain(before, told, false).unwrap_or_default());
        out.push_str(&plain(inside, told, true).unwrap_or_default());
        rest = after;
    }
    out + &plain(rest, told, false).unwrap_or_default()
}

/// Fills in the values. None when one is missing that has to be there.
fn plain(text: &str, told: &Told, strict: bool) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        let (name, after) = after.split_once('}').unwrap_or((after, ""));
        out.push_str(before);
        match value(name, told) {
            Some(v) => out.push_str(&v),
            None if strict => return None,
            None if ["person", "with", "payer", "holder"].contains(&name) => out.push_str("someone whose record was erased"),
            None => out.push_str("something"),
        }
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

fn value(name: &str, told: &Told) -> Option<String> {
    let (path, filter) = name.split_once('|').unwrap_or((name, ""));
    let (path, of) = match path.strip_prefix("was.") {
        Some(p) => (p, told.before),
        None => (path, if told.after[path].is_null() { told.before } else { told.after }),
    };
    let held = &of[path];
    match (path, filter) {
        ("person", "") => told.person.map(Into::into),
        ("with", "") => told.with.map(Into::into),
        ("holder", "") => told.holder.map(Into::into),
        ("thing", "") => thing(told),
        // Whoever pays is a member or a company.
        ("payer", "") => ["other", "company"].iter().find_map(|k| text(&told.after[k])).or_else(|| told.person.or(told.subject).map(Into::into)),
        (_, "share") => Some(format!("{}%", held.as_i64()? as f64 / 10_000.0)),
        ("subject", "") => told.subject.map(Into::into).or_else(|| text(held)),
        (_, "money") => Some(crate::memberships::words::amount(held.as_i64()?, of["currency"].as_str()?)),
        (_, "every") => Some(match held.as_str()? {
            "monthly" => "a month".into(),
            "yearly" => "a year".into(),
            other => other.into(),
        }),
        (_, "roles") => roles(held),
        (_, "gained") => rights(&told.after[path], &told.before[path]),
        (_, "lost") => rights(&told.before[path], &told.after[path]),
        (_, "changes") => changes(told),
        (_, "a") => text(held).map(|t| format!("{} {t}", article(&t))),
        (_, f) => match (f.strip_prefix("n "), held.as_i64()) {
            (Some(_), Some(0)) => None,
            (Some(word), Some(n)) => Some(if n == 1 { format!("1 {word}") } else { format!("{n} {}", many(word)) }),
            _ => text(held),
        },
    }
}

/// "The price of All Clubs", or "a price without a name" for a draft that has none yet.
fn thing(told: &Told) -> Option<String> {
    let of = |k: &str| told.after[k].as_str().or(told.before[k].as_str());
    let title = of("title")?;
    let kind = of("kind")?.replace('_', " ");
    let kind = match kind.as_str() {
        "pack" => "session pack",
        "retail" => "shop item",
        "price" => "price of",
        "offer" => "price rule",
        "entitlement" => "allowance",
        "freeze policy" => "freeze rule",
        "cancel policy" => "cancellation rule",
        "debt policy" => "rule for unpaid balances",
        "booking policy" => "booking rule",
        "requirement" => "signature rule for",
        "club details" => "details of",
        other => other,
    };
    if title.ends_with(" without a name") {
        let kind = kind.trim_end_matches(" of").trim_end_matches(" for");
        return Some(format!("{} {kind} without a name", article(kind)));
    }
    Some(format!("the {kind} {title}"))
}

/// Whether the sentence of an action has a title in it. A title in any other line is a sentence somebody wrote before there were these.
pub fn has_title(action: &str) -> bool {
    row(action, None).is_some_and(|r| [r.2, r.3].iter().any(|t| t.contains("{title}") || t.contains("{thing}")))
}

/// "One" and "unlimited" begin with a vowel, and only one of them sounds like it.
fn article(word: &str) -> &'static str {
    let word = word.to_lowercase();
    let vowel = word.starts_with(['a', 'e', 'i', 'o', 'u']);
    if vowel && !["one", "uni", "use", "eu"].iter().any(|w| word.starts_with(w)) { "an" } else { "a" }
}

fn many(word: &str) -> String {
    match word {
        "person" => "people".into(),
        _ if word.ends_with("s") => format!("{word}es"),
        _ => format!("{word}s"),
    }
}

/// `2030-01-31T18:00` reads as `2030-01-31 at 18:00`.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if s.is_empty() => None,
        Value::String(s) if s.len() == 16 && s.as_bytes()[10] == b'T' && s.as_bytes()[4] == b'-' => Some(s.replacen('T', " at ", 1)),
        Value::String(s) if s.len() > 19 && s.as_bytes()[10] == b'T' && s.as_bytes()[4] == b'-' => Some(s[..10].into()),
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "yes" } else { "no" }.into()),
        Value::Array(all) => {
            let all: Vec<String> = all.iter().filter_map(|v| v["name"].as_str().map(Into::into).or_else(|| text(v))).collect();
            (!all.is_empty()).then(|| all.join(", "))
        }
        _ => None,
    }
}

/// "Manager at Tidewater North".
fn roles(v: &Value) -> Option<String> {
    let one = |g: &Value| {
        let clubs = g["clubs"].as_array().map(|c| c.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" and "));
        Some(format!("{} at {}", g["role"].as_str()?, clubs.unwrap_or("all clubs".into())))
    };
    let all: Vec<String> = v.as_array()?.iter().filter_map(one).collect();
    (!all.is_empty()).then(|| all.join(", "))
}

/// The permissions in the first and not in the second.
fn rights(these: &Value, those: &Value) -> Option<String> {
    let none = vec![];
    let those = those.as_array().unwrap_or(&none);
    let all: Vec<&str> = these.as_array()?.iter().filter(|p| !those.contains(p)).filter_map(Value::as_str).map(access::permission).collect();
    (!all.is_empty()).then(|| all.join(", "))
}

/// "Birth date: 1990-02-03, now 1990-03-02", for each field that is different.
fn changes(told: &Told) -> Option<String> {
    let after = told.after.as_object()?;
    let shown = |k: &str| {
        !(k.ends_with("_id")
            || k.ends_with("_ids")
            || ["id", "version", "reason", "count", "part_of", "name_now", "taken", "waiting", "starts_at", "ends_at", "called", "was_on", "print"]
                .contains(&k))
    };
    let word = |v: &Value| match v {
        Value::Object(_) => None,
        Value::Array(a) if a.iter().any(|v| v.is_object() && v["name"].is_null()) => None,
        v => Some(text(v).unwrap_or("empty".into())),
    };
    let one = |(k, v): (&String, &Value)| {
        let (was, now) = (word(&told.before[k])?, word(v)?);
        let name = k.trim_end_matches("_local").replace('_', " ");
        (was != now).then(|| format!("{}{}: {was}, now {now}", name[..1].to_uppercase(), &name[1..]))
    };
    let all: Vec<String> = after.iter().filter(|(k, _)| shown(k)).filter_map(one).collect();
    (!all.is_empty()).then(|| all.join(" | "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn say_it(action: &str, before: Value, after: Value) -> (String, Vec<String>) {
        let told = Told { before: &before, after: &after, person: Some("Wren Holt"), with: None, subject: Some("Priya Shah"), holder: Some("Ada Holt") };
        let said = say(action, &told);
        (said.title, said.details)
    }

    #[test]
    fn a_plan_gets_its_article() {
        let sold = |plan: &str| say_it("membership.joined", Value::Null, json!({ "plan": plan })).0;
        assert_eq!(sold("One Club"), "Sold a One Club membership to Wren Holt");
        assert_eq!(sold("All Clubs"), "Sold an All Clubs membership to Wren Holt");
        assert_eq!(sold("Unlimited"), "Sold an Unlimited membership to Wren Holt");
        assert_eq!(sold("Family"), "Sold a Family membership to Wren Holt");
    }

    #[test]
    fn a_line_reads_as_a_sentence() {
        let was = json!({ "state": "active", "price_minor": 13545, "currency": "USD", "cadence": "monthly" });
        let (title, details) = say_it("membership.cancelled", was, json!({ "plan": "All Clubs", "ends_on": "2027-01-31", "state": "active" }));
        assert_eq!(title, "Cancelled the All Clubs membership of Wren Holt");
        assert_eq!(details, ["Ends 2027-01-31. Was: active, 135.45 USD a month"]);
        let given = json!({ "given": [{ "role": "Manager", "clubs": ["Tidewater North", "Tidewater South"] }, { "role": "Front desk", "clubs": null }] });
        assert_eq!(
            say_it("staff.roles_given", json!({}), given).0,
            "Gave Priya Shah a role: Manager at Tidewater North and Tidewater South, Front desk at all clubs"
        );
        let many = json!({ "count": 312, "part_of": "x", "plan": "Solo", "on": "2030-02-01" });
        assert_eq!(say_it("price_increase.committed", json!({}), many).0, "Raised the price of 312 memberships");
        let (_, details) = say_it("person.updated", json!({ "birth_date": "1990-02-03" }), json!({ "birth_date": "1990-03-02" }));
        assert_eq!(details, ["Birth date: 1990-02-03, now 1990-03-02"]);
    }

    #[test]
    fn a_part_says_who_pays_and_for_whom() {
        let part = json!({ "other": "Emeka Abara", "amount_minor": 2000, "currency": "USD", "starts_on": "2030-02-01" });
        let (title, details) = say_it("bill.split", Value::Null, part);
        assert_eq!(title, "Agreed that Emeka Abara pays part of the membership of Ada Holt");
        assert_eq!(details, ["20.00 USD, from 2030-02-01"]);
        let gone = say_it("bill.split_removed", json!({ "amount_minor": 2000 }), json!({ "company": "Quayside Books" }));
        assert_eq!(gone.0, "Quayside Books no longer pays part of the membership of Ada Holt");
        assert_eq!(gone.1, ["Nothing of it was billed"]);
    }

    #[test]
    fn a_record_is_named_with_its_kind() {
        let price = json!({ "kind": "price", "title": "All Clubs", "amount_minor": 12900, "currency": "USD", "starts_on": "2030-02-01", "changed": "Price: 119.00 USD, now 129.00 USD" });
        let (title, details) = say_it("content.published", Value::Null, price);
        assert_eq!(title, "Published the price of All Clubs");
        assert_eq!(details, ["From 2030-02-01, 129.00 USD", "Price: 119.00 USD, now 129.00 USD"]);
        let say = |action: &str, after: Value| say_it(action, Value::Null, after).0;
        assert_eq!(
            say("content.started", json!({ "kind": "offer", "title": "Price rule or offer without a name" })),
            "Began to write a price rule without a name"
        );
        assert_eq!(say("content.in_effect", json!({ "kind": "club_details", "title": "Tidewater Quay" })), "Put the details of Tidewater Quay into effect");
        assert_eq!(
            say("content.in_effect", json!({ "kind": "news", "title": "New pool", "state": "gone" })),
            "Took the news New pool away on the day that was set"
        );
        let dropped = say_it("content.draft_dropped", json!({ "kind": "page", "title": "Hours" }), Value::Null);
        assert_eq!(dropped.0, "Threw away the draft of the page Hours");
    }

    #[test]
    fn a_switch_says_what_was_switched() {
        let say = |after: Value| say_it("move.switched", Value::Null, after);
        assert_eq!(say(json!({ "what": "club" })).0, "Switched Priya Shah to Harbor");
        assert_eq!(say(json!({ "what": "people", "count": 3 })).0, "Switched 3 members of Priya Shah to Harbor");
        let classes = say(json!({ "what": "classes", "classes": "Morning swim" }));
        assert_eq!((classes.0.as_str(), classes.1), ("Switched classes at Priya Shah to Harbor", vec!["Morning swim".to_string()]));
        let chosen = say_it("person.switch_started", Value::Null, json!({ "along": "yes" }));
        assert_eq!(chosen.0, "Chose Wren Holt to switch to Harbor before the rest of the club");
        assert_eq!(chosen.1, ["Comes along with someone else: yes"]);
    }

    #[test]
    fn every_row_can_be_found_and_none_twice() {
        let mut seen = std::collections::HashSet::new();
        for r in all() {
            assert!(seen.insert(r.0), "{} is there twice", r.0);
            assert!(!r.1.is_empty() && !r.2.is_empty(), "{} says nothing", r.0);
            assert!(r.2.chars().next().is_some_and(|c| c.is_uppercase() || c == '{'), "{}", r.2);
            for text in [r.2, r.3] {
                assert_eq!(text.matches('[').count(), text.matches(']').count(), "{text}");
                assert_eq!(text.matches('{').count(), text.matches('}').count(), "{text}");
            }
            if r.0.contains(':') {
                assert!(all().any(|o| o.0 == named(r)), "{} needs a sentence for any other state", r.0);
            }
        }
        for (tags, _) in TOPICS {
            assert!(!tagged(&tags.split(' ').collect::<Vec<_>>()).is_empty(), "nothing has the tags {tags}");
        }
    }

    #[test]
    fn signing_in_and_looking_change_nothing() {
        let found = tagged(&["change"]);
        for one in ["session.started", "session.ended", "people.listed", "history.downloaded"] {
            assert!(!found.contains(&one), "{one}");
        }
        for one in ["membership.cancelled", "sign_in.refused", "session.cancelled", "access.refused"] {
            assert!(found.contains(&one), "{one}");
        }
    }

    #[test]
    fn permissions_read_the_same_here_and_on_the_page_for_roles() {
        let page = include_str!("../../../../web/src/pages/settings/rights.ts");
        for p in crate::auth::PERMISSIONS {
            assert!(page.contains(&format!("[\"{p}\", \"{}\"]", access::permission(p))), "{p}");
        }
    }
}
