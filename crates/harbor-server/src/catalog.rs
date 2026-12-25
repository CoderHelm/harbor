//! What is sold, for how much, and by which rules, for every other part of Harbor to ask.
//!
//! Only versions that are published and in effect on the day you ask about are read. Drafts never
//! are. Every answer carries the `version_id` it came from: store it with what you did, and
//! [`version()`] gives back the same words years later.
//!
//! | You need | Ask |
//! | --- | --- |
//! | What a plan costs somebody at a club on a day | [`price_for()`], or [`price_with_code()`] when they gave a code |
//! | The clubs a plan opens | [`entitlements()`] |
//! | The rule for a freeze or for leaving | [`rules()`], then [`Shelf::freeze()`] or [`Shelf::leaving()`] |
//! | The paperwork somebody has to sign | [`requirements()`] |
//! | The messages an occasion sets off | [`messages()`] |
//! | One version exactly as it was | [`version()`] |
//! | Today, at a club | [`today()`] |
//!
//! ```ignore
//! let on = catalog::today(&mut tx, club).await?;
//! let price = catalog::price_for(&mut tx, plan, club, Some(person), on).await?;
//! let rules = catalog::rules(&mut tx, club, on).await?;
//! let most = rules.freeze(medical, plan).and_then(|f| f.number("days_a_year"));
//! ```
//!
//! For many answers about one club and day, such as a monthly run, load a [`Shelf`] once and ask
//! it: that is one read of the database however many people there are.
//!
//! When more than one record fits, the more particular one wins: one that names the product over
//! one for everything, then one that names the club, then a price with dates over the standing one,
//! then the newest. `None` means the club has not said. What to do then is up to you.
//!
//! A plan here has the same id as its row in `catalog.plan`, which memberships point at.

use std::collections::BTreeSet;

use chrono::{Datelike, NaiveDate};
use harbor_core::content::{self, Values};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{Error, Result};

/// A published version, with its values by field name. The fields of a kind are listed in
/// `GET /v1/content/kinds`.
#[derive(Debug, Clone, FromRow)]
pub struct Version {
    pub version_id: Uuid,
    pub item_id: Uuid,
    pub kind: String,
    pub number: i32,
    pub title: String,
    /// None is every club.
    pub clubs: Vec<Uuid>,
    pub starts_on: Option<NaiveDate>,
    #[sqlx(json)]
    pub values: Values,
}

impl Version {
    pub fn number(&self, field: &str) -> Option<i64> {
        self.values.get(field)?.as_i64()
    }
    pub fn text(&self, field: &str) -> Option<&str> {
        self.values.get(field)?.as_str()
    }
    pub fn yes(&self, field: &str) -> bool {
        self.values.get(field).and_then(Value::as_bool).unwrap_or(false)
    }
    /// An amount in the smallest unit, with its currency.
    pub fn money(&self, field: &str) -> Option<(i64, &str)> {
        let v = self.values.get(field)?;
        Some((v["amount_minor"].as_i64()?, v["currency"].as_str()?))
    }
    pub fn words(&self, field: &str) -> Vec<&str> {
        self.values.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
    }
    pub fn ids(&self, field: &str) -> Vec<Uuid> {
        content::ids(&self.values, field)
    }
    /// The rows of a field such as the `steps` of an unpaid balance rule.
    pub fn rows(&self, field: &str) -> impl Iterator<Item = &Values> {
        self.values.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object)
    }
    pub fn date(&self, field: &str) -> Option<NaiveDate> {
        self.text(field)?.parse().ok()
    }
    /// Whether the record's own first and last day let it count on this one.
    pub fn runs(&self, on: NaiveDate) -> bool {
        self.date("starts_on").is_none_or(|d| d <= on) && self.date("ends_on").is_none_or(|d| d >= on)
    }
    /// Why this one goes before the others, in words.
    pub fn why(&self, field: &str) -> &'static str {
        match (self.ids(field).is_empty(), self.clubs.is_empty()) {
            (false, false) => "It is for this plan at this club.",
            (false, true) => "It is for this plan.",
            (true, false) => "It is for this club.",
            (true, true) => "It is for every plan and club.",
        }
    }
    /// How closely it is about this product at this club. None when it is not.
    fn fits(&self, field: &str, product: Uuid) -> Option<u8> {
        let named = self.ids(field);
        if !named.is_empty() && !named.contains(&product) {
            return None;
        }
        Some(u8::from(!named.is_empty()) * 4 + u8::from(!self.clubs.is_empty()))
    }
}

/// What a price rule may look at about somebody.
#[derive(Debug, Clone, Default)]
pub struct Who {
    pub age: Option<i64>,
    /// People in the household, them included.
    pub household: i64,
    pub company: Option<String>,
    /// Whole months of the membership they hold. 0 for somebody who is joining.
    pub member_months: i64,
}

impl Who {
    pub async fn of(db: &mut PgConnection, person: Uuid, on: NaiveDate) -> Result<Who> {
        let row = sqlx::query(
            "SELECT p.birth_date,
               (SELECT count(DISTINCT o.person_id) FROM people.household_member me JOIN people.household_member o ON o.household_id = me.household_id AND o.left_on IS NULL
                WHERE me.person_id = p.id AND me.left_on IS NULL) AS household,
               (SELECT min(m.starts_on) FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
                WHERE mp.person_id = p.id AND m.state IN ('active', 'frozen') AND (mp.ends_on IS NULL OR mp.ends_on >= $2)) AS since
             FROM people.person p WHERE p.id = $1",
        )
        .bind(person)
        .bind(on)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("person"))?;
        let birth: Option<NaiveDate> = row.get("birth_date");
        let since: Option<NaiveDate> = row.get("since");
        Ok(Who {
            age: birth.and_then(|b| on.years_since(b)).map(i64::from),
            household: row.get::<i64, _>("household").max(1),
            // Companies are not kept yet, so a rule for one applies only when the caller says who they work for.
            company: None,
            member_months: since.map_or(0, |s| months(s, on)),
        })
    }
}

fn months(from: NaiveDate, to: NaiveDate) -> i64 {
    let whole = i64::from(to.year() - from.year()) * 12 + i64::from(to.month()) - i64::from(from.month());
    (whole - i64::from(to.day() < from.day())).max(0)
}

/// One part of what somebody pays: the price first, then everything taken off it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ContentPriceLine)]
pub struct PriceLine {
    pub what: String,
    /// Below zero for what is taken off.
    pub amount_minor: i64,
    pub item_id: Uuid,
    pub version_id: Uuid,
    /// How many months it lasts. Missing when it stays.
    pub first_months: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ContentPrice)]
pub struct Price {
    pub amount_minor: i64,
    pub currency: String,
    pub lines: Vec<PriceLine>,
}

/// Everything in effect at one club on one day.
pub struct Shelf {
    pub club: Uuid,
    pub on: NaiveDate,
    versions: Vec<Version>,
}

pub(crate) const COLUMNS: &str = "v.id AS version_id, v.item_id, v.kind, v.number, v.title, v.clubs, v.starts_on, v.body AS values";

/// What is in effect on a day, for these kinds or for all of them, at one club or anywhere. What was published
/// while nothing followed it is left out.
pub async fn in_effect(db: &mut PgConnection, kinds: &[&str], club: Option<Uuid>, on: NaiveDate) -> Result<Vec<Version>> {
    // The latest one is found first, and only then asked whether it is for the club: a version
    // may have taken the club out.
    let sql = format!(
        "SELECT * FROM (SELECT DISTINCT ON (v.item_id) {COLUMNS}, v.retires FROM catalog.standing_version v
           WHERE (cardinality($1::text[]) = 0 OR v.kind = ANY($1)) AND (v.starts_on IS NULL OR v.starts_on <= $2)
             AND NOT EXISTS (SELECT 1 FROM catalog.not_applied n WHERE n.version_id = v.id)
           ORDER BY v.item_id, v.starts_on DESC NULLS LAST, v.number DESC) latest
         WHERE NOT retires AND ($3::uuid IS NULL OR clubs = '{{}}' OR $3 = ANY(clubs)) ORDER BY title, item_id"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(kinds).bind(on).bind(club).fetch_all(db).await?)
}

impl Shelf {
    pub async fn load(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Shelf> {
        Self::of(db, &[], club, on).await
    }

    async fn of(db: &mut PgConnection, kinds: &[&str], club: Uuid, on: NaiveDate) -> Result<Shelf> {
        Ok(Shelf { club, on, versions: in_effect(db, kinds, Some(club), on).await? })
    }

    pub(crate) fn from(versions: &[Version], club: Uuid, on: NaiveDate) -> Shelf {
        Shelf { club, on, versions: versions.iter().filter(|v| v.clubs.is_empty() || v.clubs.contains(&club)).cloned().collect() }
    }

    /// The same shelf as if this had been published. For previews.
    pub fn put(&mut self, version: Version, retires: bool) {
        self.versions.retain(|v| v.item_id != version.item_id);
        if !retires && (version.clubs.is_empty() || version.clubs.contains(&self.club)) {
            self.versions.push(version);
        }
    }

    pub fn item(&self, id: Uuid) -> Option<&Version> {
        self.versions.iter().find(|v| v.item_id == id)
    }

    pub fn all<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Version> {
        self.versions.iter().filter(move |v| v.kind == kind && v.runs(self.on))
    }

    /// The one that is most exactly about this product, then the newest.
    fn best<'a>(among: impl Iterator<Item = &'a Version>, product: Uuid) -> Option<&'a Version> {
        among.filter_map(|v| Some((v.fits("products", product)?, v.starts_on, v.item_id, v))).max_by_key(|(f, d, i, _)| (*f, *d, *i)).map(|x| x.3)
    }

    /// The price before any rule. One with dates goes before the standing one.
    pub fn standing_price(&self, product: Uuid) -> Option<&Version> {
        let dated = |v: &Version| v.date("starts_on").is_some() || v.date("ends_on").is_some();
        self.all("price")
            .filter(|v| v.ids("product").contains(&product) && v.money("amount").is_some())
            .max_by_key(|v| (dated(v), !v.clubs.is_empty(), v.starts_on, v.item_id))
    }

    /// What somebody pays. Rules never raise a price. Those that can be used together are added
    /// up, a price of their own first, then percentages, then amounts. One that cannot is used
    /// alone, and whichever way is cheapest for them is taken.
    pub fn price(&self, product: Uuid, who: Option<&Who>, code: Option<&str>) -> Option<Price> {
        let standing = self.standing_price(product)?;
        let (full, currency) = standing.money("amount")?;
        let apply = |offers: &[&Version]| -> Vec<PriceLine> {
            let (mut left, mut lines) = (full, Vec::new());
            for how in ["set", "percent", "amount"] {
                for o in offers.iter().filter(|o| o.text("change") == Some(how)) {
                    let own = o.money("amount").filter(|(_, c)| *c == currency).map(|(a, _)| a);
                    let next = match how {
                        "set" => own.map_or(left, |a| a.min(left)),
                        // Half a cent goes in favor of the member.
                        "percent" => left - (left * o.number("percent").unwrap_or(0).clamp(0, 100) + 50) / 100,
                        _ => own.map_or(left, |a| (left - a).max(0)),
                    };
                    if next < left {
                        lines.push(PriceLine {
                            what: o.title.clone(),
                            amount_minor: next - left,
                            item_id: o.item_id,
                            version_id: o.version_id,
                            first_months: o.number("first_months"),
                        });
                        left = next;
                    }
                }
            }
            lines
        };
        let open: Vec<&Version> = self.all("offer").filter(|o| o.fits("products", product).is_some() && applies(o, who, code)).collect();
        let (together, alone): (Vec<&Version>, Vec<&Version>) = open.into_iter().partition(|o| o.yes("combines"));
        let off = |lines: &Vec<PriceLine>| lines.iter().map(|l| l.amount_minor).sum::<i64>();
        let offers = std::iter::once(apply(&together)).chain(alone.iter().map(|o| apply(&[*o]))).min_by_key(off).unwrap_or_default();
        let what = self.item(product).map_or_else(|| standing.title.clone(), |p| p.title.clone());
        let first = PriceLine { what, amount_minor: full, item_id: standing.item_id, version_id: standing.version_id, first_months: None };
        Some(Price { amount_minor: full + off(&offers), currency: currency.into(), lines: std::iter::once(first).chain(offers).collect() })
    }

    pub fn entitlements(&self, product: Uuid) -> Vec<&Version> {
        self.all("entitlement").filter(|v| v.ids("products").contains(&product)).collect()
    }

    /// The rule for one kind of freeze.
    pub fn freeze(&self, kind: Uuid, product: Uuid) -> Option<&Version> {
        Self::best(self.all("freeze_policy").filter(|v| v.ids("freeze_kind").contains(&kind)), product)
    }

    /// The rule for leaving early and for taking a purchase back.
    pub fn leaving(&self, product: Uuid) -> Option<&Version> {
        Self::best(self.all("cancel_policy"), product)
    }

    /// The rule for going to another plan, for one of them or, without a name, for any.
    pub fn changing(&self, product: Uuid, into: Option<Uuid>) -> Option<&Version> {
        let to = |v: &Version| v.ids("into").is_empty() || into.is_none_or(|p| v.ids("into").contains(&p));
        Self::best(self.all("plan_change").filter(|v| to(v)), product)
    }

    /// From when a second person has to agree to an exception.
    pub fn exceptions(&self) -> Option<&Version> {
        self.all("exception_rule").max_by_key(|v| (!v.clubs.is_empty(), v.starts_on, v.item_id))
    }

    /// Every rule that would be followed for this product, one for each kind of freeze and one for leaving.
    pub fn rules(&self, product: Uuid) -> Vec<&Version> {
        let kinds: BTreeSet<Uuid> = self.all("freeze_policy").flat_map(|v| v.ids("freeze_kind")).collect();
        kinds.into_iter().filter_map(|k| self.freeze(k, product)).chain(self.leaving(product)).collect()
    }

    pub fn requirements(&self, product: Uuid) -> Vec<&Version> {
        self.all("requirement").filter(|v| v.fits("products", product).is_some()).collect()
    }
}

/// What an offer can ask of a person.
pub(crate) const ASKS: [&str; 6] = ["min_age", "max_age", "household_min", "company", "member_months_min", "member_months_max"];

fn applies(offer: &Version, who: Option<&Who>, code: Option<&str>) -> bool {
    if let Some(needed) = offer.text("code")
        && !code.is_some_and(|c| c.trim().to_lowercase() == needed.to_lowercase())
    {
        return false;
    }
    let Some(who) = who else {
        // Nobody in particular gets only what everybody gets.
        return !ASKS.iter().any(|a| offer.values.contains_key(*a));
    };
    let from = |field: &str, value: Option<i64>| offer.number(field).is_none_or(|n| value.is_some_and(|v| v >= n));
    let to = |field: &str, value: Option<i64>| offer.number(field).is_none_or(|n| value.is_some_and(|v| v <= n));
    let works_there = offer.text("company").is_none_or(|c| who.company.as_deref().is_some_and(|w| w.trim().to_lowercase() == c.to_lowercase()));
    from("min_age", who.age)
        && to("max_age", who.age)
        && from("household_min", Some(who.household))
        && from("member_months_min", Some(who.member_months))
        && to("member_months_max", Some(who.member_months))
        && works_there
}

/// The date it is now at a club.
pub async fn today(db: &mut PgConnection, club: Uuid) -> Result<NaiveDate> {
    sqlx::query_scalar("SELECT platform.local(now(), zone_moments, zone_offsets)::date FROM platform.club WHERE id = $1")
        .bind(club)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("club"))
}

/// What a plan, or anything else that is sold, costs this person at this club on this day.
/// Without a person, what it costs somebody nothing is known about.
pub async fn price_for(db: &mut PgConnection, product: Uuid, club: Uuid, person: Option<Uuid>, on: NaiveDate) -> Result<Option<Price>> {
    price_with_code(db, product, club, person, on, None).await
}

/// The same, for somebody who gave the code of an offer.
pub async fn price_with_code(
    db: &mut PgConnection,
    product: Uuid,
    club: Uuid,
    person: Option<Uuid>,
    on: NaiveDate,
    code: Option<&str>,
) -> Result<Option<Price>> {
    let who = match person {
        Some(p) => Some(Who::of(db, p, on).await?),
        None => None,
    };
    let sold = ["price", "offer", "plan", "pack", "service", "fee", "retail"];
    Ok(Shelf::of(db, &sold, club, on).await?.price(product, who.as_ref(), code))
}

/// The clubs a plan opens beside the one somebody joined, as records of the `entitlement` kind.
pub async fn entitlements(db: &mut PgConnection, product: Uuid, club: Uuid, on: NaiveDate) -> Result<Vec<Version>> {
    Ok(Shelf::of(db, &["entitlement"], club, on).await?.entitlements(product).into_iter().cloned().collect())
}

/// The rules for freezes, for leaving and for changing plan at a club on a day.
pub async fn rules(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Shelf> {
    Shelf::of(db, &["freeze_policy", "cancel_policy", "plan_change", "exception_rule"], club, on).await
}

/// Who has to sign what for this product. `document` points at the document or the form.
pub async fn requirements(db: &mut PgConnection, product: Uuid, club: Uuid, on: NaiveDate) -> Result<Vec<Version>> {
    Ok(Shelf::of(db, &["requirement"], club, on).await?.requirements(product).into_iter().cloned().collect())
}

/// The messages set off by an occasion, such as `payment_failed`.
pub async fn messages(db: &mut PgConnection, when: &str, club: Uuid, on: NaiveDate) -> Result<Vec<Version>> {
    let mut found = in_effect(db, &["message"], Some(club), on).await?;
    found.retain(|m| m.text("when") == Some(when));
    Ok(found)
}

/// One version exactly as it was published.
pub async fn version(db: &mut PgConnection, id: Uuid) -> Result<Version> {
    let sql = format!("SELECT {COLUMNS} FROM (SELECT v.*, i.kind FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id) v WHERE v.id = $1");
    sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("version"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PLAN: Uuid = Uuid::from_u128(1);
    const CLUB: Uuid = Uuid::from_u128(2);

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn shelf(rows: &[(&str, &str, Value)]) -> Shelf {
        let versions = rows.iter().enumerate().map(|(n, (kind, title, values))| Version {
            version_id: Uuid::from_u128(100 + n as u128),
            item_id: if *kind == "plan" { PLAN } else { Uuid::from_u128(10 + n as u128) },
            kind: kind.to_string(),
            number: 1,
            title: title.to_string(),
            clubs: content::clubs(values.as_object().unwrap()),
            starts_on: None,
            values: values.as_object().unwrap().clone(),
        });
        Shelf { club: CLUB, on: day("2030-06-15"), versions: versions.collect() }
    }

    fn usd(n: i64) -> Value {
        json!({ "amount_minor": n, "currency": "USD" })
    }

    fn pays(offers: &[(&str, Value)], who: Option<Who>, code: Option<&str>) -> i64 {
        let mut rows = vec![("plan", "All Clubs", json!({})), ("price", "All Clubs", json!({ "product": PLAN, "amount": usd(18_999) }))];
        rows.extend(offers.iter().map(|(t, v)| ("offer", *t, v.clone())));
        let price = shelf(&rows).price(PLAN, who.as_ref(), code).unwrap();
        assert_eq!(price.lines.iter().map(|l| l.amount_minor).sum::<i64>(), price.amount_minor);
        price.amount_minor
    }

    #[test]
    fn the_cheapest_allowed_way_is_taken_and_nothing_raises_a_price() {
        let ten = |combines| json!({ "change": "percent", "percent": 10, "combines": combines });
        let twenty_off = |combines| json!({ "change": "amount", "amount": usd(2_000), "combines": combines });
        assert_eq!(pays(&[], None, None), 18_999);
        assert_eq!(pays(&[("Ten", ten(false))], None, None), 17_099);
        assert_eq!(pays(&[("Ten", ten(false)), ("Twenty", twenty_off(false))], None, None), 16_999);
        assert_eq!(pays(&[("Twenty", twenty_off(true)), ("Ten", ten(true))], None, None), 15_099);
        // One used alone beats two together when it is worth more.
        let half = json!({ "change": "percent", "percent": 50 });
        assert_eq!(pays(&[("Twenty", twenty_off(true)), ("Ten", ten(true)), ("Half", half)], None, None), 9_499);
        assert_eq!(pays(&[("Dear", json!({ "change": "set", "amount": usd(30_000) }))], None, None), 18_999);
        assert_eq!(pays(&[("Free", json!({ "change": "amount", "amount": usd(90_000) }))], None, None), 0);
        assert_eq!(pays(&[("Euro", json!({ "change": "set", "amount": { "amount_minor": 1, "currency": "EUR" } }))], None, None), 18_999);
    }

    #[test]
    fn a_rule_is_only_for_who_it_names() {
        let with = |v: Value| {
            json!({ "change": "set", "amount": usd(1), "x": 0 })
                .as_object()
                .unwrap()
                .clone()
                .into_iter()
                .chain(v.as_object().unwrap().clone())
                .collect::<Values>()
        };
        let who = Who { age: Some(66), household: 3, company: Some("Quayside Print".into()), member_months: 12 };
        for (rule, gets) in [
            (json!({ "min_age": 65 }), true),
            (json!({ "min_age": 66, "max_age": 66 }), true),
            (json!({ "min_age": 67 }), false),
            (json!({ "max_age": 65 }), false),
            (json!({ "household_min": 3 }), true),
            (json!({ "household_min": 4 }), false),
            (json!({ "company": "quayside print" }), true),
            (json!({ "company": "Other" }), false),
            (json!({ "member_months_min": 12 }), true),
            (json!({ "member_months_max": 0 }), false),
            (json!({ "clubs": [Uuid::from_u128(3)] }), true),
            (json!({ "products": [Uuid::from_u128(3)] }), false),
            (json!({ "starts_on": "2030-06-15", "ends_on": "2030-06-15" }), true),
            (json!({ "ends_on": "2030-06-14" }), false),
            (json!({ "starts_on": "2030-06-16" }), false),
        ] {
            let offer = Value::Object(with(rule.clone()));
            assert_eq!(pays(&[("Rule", offer.clone())], Some(who.clone()), None) == 1, gets, "{rule}");
        }
        // Without knowing who it is, a rule about them is not used.
        assert_eq!(pays(&[("Senior", Value::Object(with(json!({ "min_age": 65 }))))], None, None), 18_999);
        let coded = Value::Object(with(json!({ "code": "SPRING" })));
        assert_eq!(pays(&[("Spring", coded.clone())], None, None), 18_999);
        assert_eq!(pays(&[("Spring", coded)], None, Some(" spring ")), 1);
    }

    #[test]
    fn the_more_particular_record_wins() {
        let s = shelf(&[
            ("plan", "All Clubs", json!({})),
            ("price", "Everywhere", json!({ "product": PLAN, "amount": usd(100) })),
            ("price", "Here", json!({ "product": PLAN, "amount": usd(90), "clubs": [CLUB] })),
            ("price", "June", json!({ "product": PLAN, "amount": usd(80), "ends_on": "2030-06-30" })),
            ("price", "July", json!({ "product": PLAN, "amount": usd(70), "starts_on": "2030-07-01" })),
            ("freeze_policy", "Any", json!({ "freeze_kind": Uuid::from_u128(5), "days_a_year": 30 })),
            ("freeze_policy", "Here", json!({ "freeze_kind": Uuid::from_u128(5), "days_a_year": 40, "clubs": [CLUB] })),
            ("freeze_policy", "This plan", json!({ "freeze_kind": Uuid::from_u128(5), "days_a_year": 60, "products": [PLAN] })),
            ("freeze_policy", "Another plan", json!({ "freeze_kind": Uuid::from_u128(5), "days_a_year": 99, "products": [Uuid::from_u128(77)] })),
            ("freeze_policy", "Medical", json!({ "freeze_kind": Uuid::from_u128(6), "products": [PLAN], "clubs": [CLUB] })),
        ]);
        assert_eq!(s.price(PLAN, None, None).unwrap().amount_minor, 80);
        let days = |plan| s.freeze(Uuid::from_u128(5), plan).unwrap().number("days_a_year");
        assert_eq!((days(PLAN), days(Uuid::from_u128(77)), days(Uuid::from_u128(78))), (Some(60), Some(99), Some(40)));
        assert_eq!(s.freeze(Uuid::from_u128(6), PLAN).unwrap().title, "Medical");
        assert!(s.freeze(Uuid::from_u128(6), Uuid::from_u128(77)).is_none() && s.leaving(PLAN).is_none());
        assert_eq!(s.rules(PLAN).len(), 2);
    }

    #[test]
    fn months_are_whole() {
        assert_eq!(months(day("2030-01-31"), day("2030-02-28")), 0);
        assert_eq!(months(day("2029-06-15"), day("2030-06-15")), 12);
        assert_eq!(months(day("2030-07-01"), day("2030-06-15")), 0);
    }
}
