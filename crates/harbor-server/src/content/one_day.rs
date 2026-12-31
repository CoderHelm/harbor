//! Other hours on one day, for many clubs at once.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate, NaiveTime};
use harbor_core::content::{self, Values};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::draft::insert;
use super::publish::{alone, go};
use super::{by_code, kind_of, stored, today};
use crate::auth::Caller;
use crate::bulk::actions::{ALREADY, Choice, Looked, Part, Seen};
use crate::error::{Error, Result};
use crate::list_kinds;

const RIGHTS: [&str; 2] = ["content.write", "content.publish"];

/// What is asked: closed on a day, or other hours.
#[derive(Deserialize)]
struct Day {
    on: NaiveDate,
    #[serde(default)]
    closed: bool,
    opens: Option<String>,
    closes: Option<String>,
    why: Option<String>,
}

impl Day {
    fn read(set: &Value, now: NaiveDate) -> Result<Self> {
        let day: Day =
            serde_json::from_value(set.clone()).map_err(|_| Error::invalid("set", "Send the day as on, and either closed or both opens and closes."))?;
        if day.on < now {
            return Err(Error::invalid("on", "This day is over. Choose today or a later one."));
        }
        let time = |text: &Option<String>| text.as_deref().and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok());
        match (day.closed, time(&day.opens), time(&day.closes)) {
            (true, None, None) if day.opens.is_none() && day.closes.is_none() => Ok(day),
            (true, ..) => Err(Error::invalid("closed", "A day is closed or has hours, not both.")),
            (false, Some(opens), Some(closes)) if opens < closes => Ok(day),
            (false, Some(_), Some(_)) => Err(Error::invalid("closes", "It closes before it opens.")),
            _ => Err(Error::invalid("opens", "Send opens and closes as hours and minutes, such as 09:00.")),
        }
    }

    fn line(&self) -> Value {
        let mut line = json!({ "on": self.on });
        if self.closed {
            line["closed"] = json!(true);
        } else {
            (line["opens"], line["closes"]) = (json!(self.opens), json!(self.closes));
        }
        if let Some(why) = self.why.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
            line["why"] = json!(why);
        }
        line
    }
}

/// The hours of some clubs, or of every club when `clubs` is empty.
#[derive(FromRow)]
struct Hours {
    item_id: Uuid,
    title: String,
    body: Value,
    clubs: Vec<Uuid>,
    newest: i32,
    draft: bool,
    later: bool,
}

/// What members see now of each record that is about one of these clubs.
async fn hours(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Hours>> {
    Ok(sqlx::query_as(
        "SELECT v.item_id, v.title, v.body, v.clubs, (SELECT max(number) FROM catalog.version WHERE item_id = v.item_id) AS newest,
           EXISTS (SELECT 1 FROM catalog.draft d WHERE d.item_id = v.item_id) AS draft,
           EXISTS (SELECT 1 FROM catalog.standing_version s WHERE s.item_id = v.item_id AND s.starts_on > platform.today(NULL)) AS later
         FROM (SELECT DISTINCT ON (item_id) * FROM catalog.standing_version WHERE kind = 'club_details' AND (starts_on IS NULL OR starts_on <= platform.today(NULL))
               ORDER BY item_id, starts_on DESC NULLS LAST, number DESC) v
         WHERE NOT v.retires AND (cardinality(v.clubs) = 0 OR v.clubs && $1) ORDER BY cardinality(v.clubs) = 0, v.item_id",
    )
    .bind(ids)
    .fetch_all(db)
    .await?)
}

fn said(line: &Value) -> String {
    let text = |f: &str| line[f].as_str().unwrap_or_default().to_string();
    let hours = if line["closed"] == json!(true) { "Closed".into() } else { format!("{} to {}", text("opens"), text("closes")) };
    if line["why"].is_string() { format!("{hours}, {}", text("why")) } else { hours }
}

/// When a club is open on this day as it stands: by a line for the day, or else by its week.
fn now(body: &Value, on: NaiveDate) -> Option<String> {
    let lines = |f: &str| body[f].as_array().cloned().unwrap_or_default();
    if let Some(line) = lines("other_days").iter().find(|l| l["on"] == json!(on)) {
        return Some(said(line));
    }
    let week = lines("hours");
    let whole: Vec<&Value> = week.iter().filter(|h| h["area"].is_null()).collect();
    let day = json!(on.weekday().to_string().to_lowercase());
    let its: Vec<String> = whole
        .iter()
        .filter(|h| h["days"].as_array().is_some_and(|d| d.contains(&day)))
        .map(|h| said(&json!({ "opens": h["opens"], "closes": h["closes"] })))
        .collect();
    match (whole.is_empty(), its.is_empty()) {
        (true, _) => None,
        (_, true) => Some("Closed".into()),
        _ => Some(its.join(", ")),
    }
}

/// The values of a record with this day in it, in place of what it said about the day before.
fn with(body: &Value, on: NaiveDate, line: &Value) -> Values {
    let mut values = body.as_object().cloned().unwrap_or_default();
    let mut days: Vec<Value> = values.get("other_days").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    days.retain(|d| d["on"] != json!(on));
    days.push(line.clone());
    days.sort_by_key(|d| d["on"].as_str().map(str::to_string));
    values.insert("other_days".into(), json!(days));
    values
}

pub async fn look(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>) -> Result<Looked> {
    let day = Day::read(choice.set, today(db, choice.ids).await?)?;
    let line = day.line();
    let clubs: Vec<(Uuid, String, String)> = sqlx::query_as("SELECT id, name, state FROM platform.club ORDER BY name").fetch_all(&mut *db).await?;
    let all = hours(db, choice.ids).await?;
    let mine = |id: &Uuid| RIGHTS.iter().all(|r| caller.need_at(r, *id).is_ok());
    let mut rows = Vec::new();
    for (id, name, state) in clubs.iter().filter(|c| choice.ids.contains(&c.0) && mine(&c.0)) {
        let its = all.iter().find(|h| h.clubs.is_empty() || h.clubs.contains(id));
        let others = |h: &Hours| -> Vec<&(Uuid, String, String)> {
            clubs.iter().filter(|c| c.2 != "closed" && (h.clubs.is_empty() || h.clubs.contains(&c.0)) && !choice.chosen.contains(&c.0)).collect()
        };
        let cannot = |key: String, why: String| Some((key, why));
        let why = match its {
            _ if state == "closed" => cannot("closed".into(), "Not open any more".into()),
            None => cannot("no_hours".into(), "No hours yet".into()),
            Some(h) if h.body["other_days"].as_array().is_some_and(|d| d.contains(&line)) => cannot(ALREADY.into(), "Already so".into()),
            Some(h) if h.draft => cannot("draft".into(), "Has a draft".into()),
            Some(h) if h.later => cannot("later".into(), "Has a change that waits for its day".into()),
            Some(h) => match others(h).as_slice() {
                [] if RIGHTS.iter().any(|r| !list_kinds::covers(caller, r, Some(h.clubs.as_slice()).filter(|c| !c.is_empty()))) => {
                    cannot("gone".into(), "Not there any more, or your role does not cover it".into())
                }
                [] => None,
                // A club somebody does not look after is counted and not named.
                [first, more @ ..] => {
                    let named = if mine(&first.0) { first.1.clone() } else { "another club".into() };
                    let more = match more.len() {
                        0 => String::new(),
                        1 => " and 1 other".into(),
                        n => format!(" and {n} others"),
                    };
                    cannot(format!("shares:{}", h.item_id), format!("Shares its hours with {named}{more}"))
                }
            },
        };
        let was = its.and_then(|h| now(&h.body, day.on));
        rows.push(Seen { id: *id, name: name.clone(), detail: None, was, value: Some(said(&line)), note: None, cannot: why });
    }
    let effect = vec![("Day", day.on.format("%A, %B %-d, %Y").to_string()), ("Hours", said(&line))];
    Ok(Looked { rows, effect })
}

/// Writes the day into each record and publishes it, as a person does who opens it, changes the day and presses Publish.
pub async fn act(tx: &mut PgConnection, caller: &Caller, choice: Choice<'_>, part: Part) -> Result<()> {
    alone(tx).await?;
    let day = Day::read(choice.set, today(tx, choice.ids).await?)?;
    let kinds = by_code(tx).await?;
    let kind = kind_of(&kinds, "club_details")?;
    let line = day.line();
    // Two of the chosen clubs may share one record.
    let records: BTreeMap<Uuid, Hours> = hours(tx, choice.ids).await?.into_iter().map(|h| (h.item_id, h)).collect();
    let mut set = Vec::new();
    for h in records.values() {
        let values = content::shape(kind, &with(&h.body, day.on, &line)).map_err(|w| Error::invalid(&w.field, w.message))?;
        if !insert(tx, h.item_id, &h.title, &values, false, Some(h.newest), None, &caller.actor()).await? {
            return Err(Error::conflict("Somebody began a draft of these hours just now."));
        }
        set.extend(stored(tx, h.item_id, true).await?);
    }
    go(tx, caller, &set, None, None, Some(part)).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    #[test]
    fn a_day_is_closed_or_has_hours() {
        let read = |set: Value| Day::read(&set, day("2030-01-10")).map(|d| d.line());
        assert_eq!(read(json!({ "on": "2030-01-10", "closed": true, "why": " Snow " })).unwrap(), json!({ "on": "2030-01-10", "closed": true, "why": "Snow" }));
        assert_eq!(
            read(json!({ "on": "2030-01-11", "opens": "08:00", "closes": "12:00" })).unwrap(),
            json!({ "on": "2030-01-11", "opens": "08:00", "closes": "12:00" })
        );
        for wrong in [
            json!(null),
            json!({ "closed": true }),
            json!({ "on": "2030-01-09", "closed": true }),
            json!({ "on": "2030-01-10" }),
            json!({ "on": "2030-01-10", "closed": true, "opens": "08:00", "closes": "12:00" }),
            json!({ "on": "2030-01-10", "opens": "08:00" }),
            json!({ "on": "2030-01-10", "opens": "12:00", "closes": "08:00" }),
            json!({ "on": "2030-01-10", "opens": "noon", "closes": "13:00" }),
        ] {
            assert!(read(wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_day_takes_the_place_of_what_was_said_about_it() {
        let body = json!({ "name": "Foundry", "hours": [{ "days": ["thu", "fri"], "opens": "06:00", "closes": "22:00" }, { "days": ["thu"], "opens": "07:00", "closes": "20:00", "area": "Pool" }],
            "other_days": [{ "on": "2030-01-20", "closed": true }, { "on": "2030-01-10", "closed": true, "why": "Snow" }] });
        // The tenth of January 2030 is a Thursday.
        assert_eq!(now(&body, day("2030-01-10")).as_deref(), Some("Closed, Snow"));
        assert_eq!(now(&body, day("2030-01-17")).as_deref(), Some("06:00 to 22:00"));
        assert_eq!(now(&body, day("2030-01-19")).as_deref(), Some("Closed"));
        assert_eq!(now(&json!({}), day("2030-01-19")), None);
        let line = json!({ "on": "2030-01-10", "opens": "08:00", "closes": "12:00" });
        let values = with(&body, day("2030-01-10"), &line);
        assert_eq!(values["other_days"], json!([line, { "on": "2030-01-20", "closed": true }]));
        assert_eq!(values["name"], "Foundry");
    }
}
