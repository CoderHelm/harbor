//! The sentences of the audit log, a file for each area.
//!
//! `{name}` is a value of the line, from after the change or else from before it, and `{was.name}` is from before it.
//! `{person}`, `{with}` and `{subject}` are names as they are today. A part in square brackets is left out when a value
//! in it is missing. `{thing}` is a record of the content system with its kind, such as "the price of All Clubs".
//! A filter after a bar says how a value is written.

mod access;
mod billing;
mod connected;
mod content;
mod data;
mod desk;
mod members;
mod memberships;
mod people;
mod schedule;

use serde_json::Value;

/// The action, its tags, the sentence and what follows it. An action can end in `:state` for a sentence of its own.
pub type Row = (&'static str, &'static str, &'static str, &'static str);

/// The value of a line that chooses among the sentences of an action.
const STATES: &[(&str, &str)] = &[
    ("membership.changed", "change"),
    ("membership.change_undone", "change"),
    ("membership.state_changed", "state"),
    ("membership.exception_answered", "approved"),
    ("booking.made", "state"),
    ("enrolment.made", "state"),
    ("rental.answered", "state"),
    ("place.sold", "how"),
    ("program.price_set", "money"),
    ("payment_failure.decided", "action"),
    ("content.in_effect", "state"),
    ("person.adult_said", "adult_said"),
    ("sign_in.rule_changed", "directory_only"),
    ("role.directory_changed", "needs_directory"),
    ("session.proved_again", "with"),
    ("move.rehearsed", "what"),
    ("move.switched", "what"),
    ("move.returned", "what"),
    ("move.list_fetched", "file"),
];

pub fn all() -> impl Iterator<Item = &'static Row> {
    [access::ROWS, people::ROWS, memberships::ROWS, billing::ROWS, schedule::ROWS, desk::ROWS, content::ROWS, data::ROWS, members::ROWS, connected::ROWS]
        .into_iter()
        .flatten()
}

/// The sentence of an action, and the one for this state of it when there is one.
pub fn row(action: &str, state: Option<&str>) -> Option<&'static Row> {
    let own = state.and_then(|s| all().find(|r| r.0.split_once(':').is_some_and(|(a, of)| a == action && of == s)));
    own.or_else(|| all().find(|r| r.0 == action))
}

fn state_key(action: &str) -> Option<&'static str> {
    STATES.iter().find(|s| s.0 == action).map(|s| s.1)
}

/// The words a state has in `after`.
fn state(action: &str, after: &Value) -> Option<String> {
    match &after[state_key(action)?] {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Something is different after it. Reading leaves things as they are, and so does signing in or out.
fn alters(row: &Row) -> bool {
    !row.1.split(' ').any(|t| ["look", "visit"].contains(&t))
}

/// An action, all of it or only in some states.
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    pub action: &'static str,
    /// The value that holds the state, and the states that count. With `others`, every state but these.
    pub only: Option<(&'static str, Vec<&'static str>, bool)>,
}

/// The actions that have all of these tags. `change` is every action that changed something or was refused.
pub fn tagged(tags: &[&str]) -> Vec<Chosen> {
    let fits = |r: &Row| tags.iter().all(|t| if *t == "change" { alters(r) } else { r.1.split(' ').any(|o| o == *t) });
    let mut found = Vec::new();
    for base in all().filter(|r| !r.0.contains(':')) {
        let action = base.0;
        let states: Vec<(&str, bool)> = all().filter_map(|r| r.0.split_once(':').filter(|(a, _)| *a == action).map(|(_, s)| (s, fits(r)))).collect();
        let of = |wanted: bool| states.iter().filter(|s| s.1 == wanted).map(|s| s.0).collect::<Vec<_>>();
        let only = match (fits(base), state_key(action)) {
            (true, Some(key)) if states.iter().any(|s| !s.1) => Some((key, of(false), true)),
            (true, _) => None,
            (false, Some(key)) if states.iter().any(|s| s.1) => Some((key, of(true), false)),
            (false, _) => continue,
        };
        found.push(Chosen { action, only });
    }
    found
}

/// What can be asked for, and what it is called on a list of choices.
pub const TOPICS: &[(&str, &str)] = &[
    ("change", "Changes only"),
    ("membership", "Memberships"),
    ("membership sell", "Memberships sold"),
    ("membership cancel", "Memberships cancelled"),
    ("membership freeze", "Memberships frozen"),
    ("exception", "Exceptions"),
    ("price", "Prices"),
    ("payment", "Payments"),
    ("method", "Payment methods"),
    ("refund", "Refunds"),
    ("invoice", "Bills"),
    ("credit", "Credit"),
    ("debt", "Unpaid balances"),
    ("run", "Billing runs"),
    ("payout", "Payouts"),
    ("booking", "Bookings"),
    ("booking cancel", "Bookings cancelled"),
    ("class", "Classes and the schedule"),
    ("class cancel", "Classes cancelled"),
    ("program", "Programs and teams"),
    ("instructor", "Coaches"),
    ("room", "Rooms"),
    ("entry", "Doors and check-in"),
    ("sale", "Front desk sales"),
    ("drawer", "Cash drawers"),
    ("stock", "Stock"),
    ("person", "Members' details"),
    ("household", "Households"),
    ("rights", "Rights for someone else"),
    ("block", "Blocks"),
    ("note", "Notes"),
    ("company", "Companies"),
    ("document", "Documents"),
    ("health", "Health answers"),
    ("message", "Messages"),
    ("content", "Plans, prices and hours"),
    ("content publish", "Published"),
    ("access", "Access"),
    ("access give", "Access given"),
    ("access take", "Access removed"),
    ("signin", "Signing in"),
    ("key", "API keys"),
    ("look", "Opened or downloaded"),
    ("refused", "Not allowed"),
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
    /// What the club counts in, for an amount that came without its currency.
    pub currency: Option<&'a str>,
}

pub struct Said {
    pub title: String,
    pub details: Vec<String>,
}

/// An action without a sentence still reads as words: "Machine code made".
fn plainly(action: &str) -> String {
    let words = action.replace(['.', '_'], " ");
    words[..1].to_uppercase() + &words[1..]
}

pub fn say(action: &str, told: &Told) -> Said {
    let Some(row) = row(action, state(action, told.after).as_deref()) else {
        return Said { title: told.after["title"].as_str().map_or_else(|| plainly(action), Into::into), details: vec![] };
    };
    let details = fill(row.3, told).split(" | ").map(str::trim).filter(|d| !d.is_empty()).map(Into::into).collect();
    Said { title: fill(row.2, told), details }
}

/// The names a sentence gets from the database.
const NAMES: &[&str] = &["person", "with", "payer", "subject", "thing"];

/// What keeps a line from being read as a sentence. None when all is well.
pub fn lacks(action: &str, before: Option<&Value>, after: Option<&Value>) -> Option<String> {
    let (before, after) = (before.unwrap_or(&Value::Null), after.unwrap_or(&Value::Null));
    let Some(row) = row(action, state(action, after).as_deref()) else {
        return Some(format!("{action} has no sentence in src/history/words"));
    };
    let told = Told { before, after, person: Some("x"), with: Some("x"), subject: Some("x"), currency: Some("USD") };
    let must = row.2.split('[').map(|p| p.split_once(']').map_or(p, |x| x.1));
    let names = must.flat_map(|p| p.split('{').skip(1).filter_map(|n| n.split_once('}')).map(|n| n.0));
    names.filter(|n| !NAMES.contains(n)).find(|n| value(n, &told).is_none()).map(|n| format!("the sentence of {action} needs {n}, and the line has none"))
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
            None if ["person", "with", "payer"].contains(&name) => out.push_str("someone"),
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
        ("thing", "") => thing(told),
        // A company pays too.
        ("payer", "") => told.person.or(told.subject).map(Into::into),
        (_, "share") => Some(format!("{}%", held.as_i64()? as f64 / 10_000.0)),
        ("subject", "") => told.subject.map(Into::into).or_else(|| text(held)),
        (_, "money") => Some(money(held.as_i64()?, of["currency"].as_str().or(told.currency)?)),
        (_, "words") => text(held).map(|t| t.replace('_', " ")),
        (_, "roles") => roles(held),
        (_, "more") => apart(&told.after[path], &told.before[path]),
        (_, "fewer") => apart(&told.before[path], &told.after[path]),
        (_, "gained") => rights(&told.after[path], &told.before[path]),
        (_, "lost") => rights(&told.before[path], &told.after[path]),
        (_, "changes") => changes(told),
        (_, "fields") => Some(fields(told)),
        (_, "a") => text(held).map(|t| format!("{} {t}", article(&t))),
        (_, f) => match (f.strip_prefix("n "), held.as_i64()) {
            (Some(_), Some(0)) => None,
            (Some(word), Some(n)) => Some(if n == 1 { format!("1 {word}") } else { format!("{n} {}", many(word)) }),
            _ => text(held),
        },
    }
}

/// `135.45 USD`, and never below nothing: who owes whom is said in words.
fn money(minor: i64, currency: &str) -> String {
    format!("{} {currency}", harbor_core::money::format(minor.abs(), currency))
}

/// The words in the first list and not in the second.
fn apart(these: &Value, those: &Value) -> Option<String> {
    let none = vec![];
    let those = those.as_array().unwrap_or(&none);
    let all: Vec<&str> = these.as_array()?.iter().filter(|p| !those.contains(p)).filter_map(Value::as_str).collect();
    (!all.is_empty()).then(|| all.join(", "))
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

/// "One" and "unlimited" begin with a vowel, and only one of them sounds like it.
fn article(word: &str) -> &'static str {
    let word = word.to_lowercase();
    let vowel = word.starts_with(['a', 'e', 'i', 'o', 'u']);
    if vowel && !["one", "uni", "use", "eu"].iter().any(|w| word.starts_with(w)) { "an" } else { "a" }
}

fn many(word: &str) -> String {
    match word {
        "person" => "people".into(),
        "class" => "classes".into(),
        _ if word.ends_with("ch") => format!("{word}es"),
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
pub(super) fn roles(v: &Value) -> Option<String> {
    let names = |v: &Value| v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>();
    let one = |g: &Value| {
        let at = if g["clubs"].is_null() { vec!["all clubs".into()] } else { [names(&g["clubs"]), names(&g["regions"])].concat() };
        let role = g["role"].as_str()?;
        Some(if at.is_empty() { role.into() } else { format!("{role} at {}", at.join(" and ")) })
    };
    let all: Vec<String> = v.as_array()?.iter().filter_map(one).collect();
    Some(if all.is_empty() { "no role".into() } else { all.join(", ") })
}

/// The permissions in the first and not in the second.
fn rights(these: &Value, those: &Value) -> Option<String> {
    let none = vec![];
    let those = those.as_array().unwrap_or(&none);
    let all: Vec<&str> = these.as_array()?.iter().filter(|p| !those.contains(p)).filter_map(Value::as_str).map(access::permission).collect();
    (!all.is_empty()).then(|| all.join(", "))
}

/// Whether a value says something to whoever reads the line.
fn shown(key: &str) -> bool {
    !(key.ends_with("_id")
        || key.ends_with("_ids")
        || ["id", "version", "reason", "count", "part_of", "name_now", "taken", "waiting", "starts_at", "ends_at", "called", "was_on", "print", "shades"]
            .contains(&key))
}

/// What a field is called where its own name says too little.
const FIELDS: &[(&str, &str)] =
    &[("holds", "capacity"), ("kind", "type"), ("state", "status"), ("low_at", "low stock level"), ("rates", "member prices"), ("coaches", "coach profiles")];

fn field(key: &str) -> String {
    FIELDS.iter().find(|f| f.0 == key).map_or_else(|| key.trim_end_matches("_local").replace('_', " "), |f| f.1.into())
}

/// "Birth date: 1990-02-03, now 1990-03-02", for each field that is different.
fn changes(told: &Told) -> Option<String> {
    let after = told.after.as_object()?;
    let word = |v: &Value| match v {
        Value::Object(_) => None,
        Value::Array(a) if a.iter().any(|v| v.is_object() && v["name"].is_null()) => None,
        v => Some(text(v).unwrap_or("empty".into())),
    };
    let one = |(k, v): (&String, &Value)| {
        let (was, now) = (word(&told.before[k])?, word(v)?);
        let name = field(k);
        (was != now).then(|| format!("{}{}: {was}, now {now}", name[..1].to_uppercase(), &name[1..]))
    };
    let all: Vec<String> = after.iter().filter(|(k, _)| shown(k)).filter_map(one).collect();
    (!all.is_empty()).then(|| all.join(" | "))
}

/// "Name and roles" for the fields that are different, and "details" for more than three.
fn fields(told: &Told) -> String {
    let differs = |(k, v): &(&String, &Value)| shown(k) && told.before.get(k).is_some_and(|was| was != *v);
    let all: Vec<String> = told.after.as_object().into_iter().flatten().filter(differs).map(|(k, _)| field(k)).collect();
    match &all[..] {
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, two, three] => format!("{one}, {two} and {three}"),
        _ => "details".into(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn told(action: &str, before: Value, after: Value) -> Said {
        let told =
            Told { before: &before, after: &after, person: Some("Wren Holt"), with: Some("Ada Holt"), subject: Some("Priya Shah"), currency: Some("USD") };
        say(action, &told)
    }

    #[test]
    fn a_line_reads_as_a_sentence() {
        let said = told(
            "membership.changed",
            json!({ "price_minor": 12_900, "currency": "USD", "plan": "All Clubs" }),
            json!({ "change": "cancel", "plan": "All Clubs", "ends_on": "2030-01-31" }),
        );
        assert_eq!((said.title.as_str(), &said.details[0][..]), ("Cancelled the All Clubs membership of Wren Holt", "Ends 2030-01-31."));
        assert_eq!(told("refund.asked", Value::Null, json!({ "amount_minor": 13_545 })).title, "Refunded Wren Holt 135.45 USD");
        assert_eq!(told("booking.made", Value::Null, json!({ "name": "Yoga", "state": "waiting" })).title, "Added Wren Holt to the waitlist of Yoga");
        assert_eq!(told("drawer.opened", Value::Null, json!({ "amount_minor": 20_000, "currency": "EUR" })).title, "Opened a cash drawer with 200.00 EUR");
        let both = [json!({ "role": "Manager", "clubs": ["Tidewater North"], "regions": ["Coast"] }), json!({ "role": "Front desk", "clubs": null })];
        let said = told("staff.changed", json!({ "roles": [] }), json!({ "roles": both }));
        assert_eq!(said.title, "Changed the roles of Priya Shah");
        assert_eq!(said.details, ["no role, now Manager at Tidewater North and Coast, Front desk at all clubs"]);
        let room = |holds, setup| json!({ "name": "Big Pool", "holds": holds, "setup_minutes": setup, "version": holds });
        assert_eq!(told("space.changed", room(20, 0), room(20, 10)).title, "Changed the setup minutes of Priya Shah");
        assert_eq!(told("space.changed", room(20, 0), room(24, 10)).title, "Changed the capacity and setup minutes of Priya Shah");
        assert_eq!(told("space.changed", room(20, 0), room(20, 0)).title, "Changed the details of Priya Shah");
        let said = told("region.changed", json!({ "clubs": ["A", "B"] }), json!({ "clubs": ["B", "C"] }));
        assert_eq!(said.details, ["Added: C", "Removed: A"]);
        assert_eq!(told("cancel_membership.asked", Value::Null, json!({})).title, "Asked the other system to cancel the membership of Wren Holt");
        // A line of an older version of Harbor.
        assert_eq!(told("kiosk.painted", Value::Null, json!({})).title, "Kiosk painted");
    }

    #[test]
    fn a_line_that_cannot_be_read_is_found_where_it_is_written() {
        assert!(lacks("kiosk.painted", None, None).unwrap().contains("no sentence"));
        assert!(lacks("drawer.opened", None, Some(&json!({}))).unwrap().contains("amount_minor|money"));
        assert_eq!(lacks("drawer.opened", None, Some(&json!({ "amount_minor": 1 }))), None);
    }

    #[test]
    fn each_action_has_one_sentence_and_each_topic_finds_some() {
        let mut seen = std::collections::BTreeSet::new();
        for row in all() {
            assert!(seen.insert(row.0), "{} is there twice", row.0);
            if let Some((action, _)) = row.0.split_once(':') {
                assert!(all().any(|r| r.0 == action) && state_key(action).is_some(), "{} needs a sentence for every other state", row.0);
            }
            for text in [row.2, row.3] {
                assert!(text.matches('[').count() == text.matches(']').count() && text.matches('{').count() == text.matches('}').count(), "{text}");
            }
        }
        for (what, _) in TOPICS {
            assert!(!tagged(&what.split(' ').collect::<Vec<_>>()).is_empty(), "nothing is called {what}");
        }
    }

    #[test]
    fn a_change_counts_in_the_states_that_fit() {
        let of = |action: &str, all: Vec<Chosen>| all.into_iter().find(|c| c.action == action).map(|c| c.only);
        assert_eq!(of("membership.changed", tagged(&["membership", "freeze"])), Some(Some(("change", vec!["freeze"], false))));
        assert_eq!(of("membership.changed", tagged(&["membership"])), Some(None));
        assert_eq!(of("membership.joined", tagged(&["membership", "freeze"])), None);
    }

    #[test]
    fn permissions_are_called_what_the_page_for_roles_calls_them() {
        let page = include_str!("../../../../web/src/pages/settings/rights.ts");
        for code in crate::auth::PERMISSIONS {
            assert_ne!(access::permission(code), *code, "{code} has no name");
            assert!(page.contains(&format!("[\"{code}\", \"{}\"]", access::permission(code))), "{code} is called something else on the page");
        }
    }
}
