//! The copy a person gets of what is held about them (Articles 15 and 20): a page to read, the same as files for a
//! program, and their papers. Made from the one list in `held`. Nothing about anybody else is in it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;

use harbor_core::check::Folder;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use super::held::{self, End, Held, PURPOSES, Purpose, stores};
use super::ids;
use crate::app::App;
use crate::db::fixed;
use crate::documents;
use crate::merge::pointing_at;

const OTHER: &str = "another person";

fn has(list: &str, column: &str) -> bool {
    list.split_whitespace().any(|c| c == column)
}

/// The names and addresses of somebody else, which must not be in the copy.
#[derive(Default)]
struct Others {
    ids: HashSet<String>,
    /// Longest first, in small letters.
    words: Vec<String>,
}

impl Others {
    fn clean(&self, value: &mut Value) {
        match value {
            Value::String(text) if self.ids.contains(text.as_str()) => *text = OTHER.into(),
            Value::String(text) => {
                for word in &self.words {
                    *text = without(text, word);
                }
            }
            Value::Array(list) => list.iter_mut().for_each(|v| self.clean(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.clean(v)),
            _ => {}
        }
    }
}

/// Replaces a word, whatever its capitals, where it stands by itself.
fn without(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut before: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let whole = !before.is_some_and(char::is_alphanumeric);
        if whole
            && let Some(len) = starts(rest, word)
            && !rest[len..].chars().next().is_some_and(char::is_alphanumeric)
        {
            out.push_str(OTHER);
            before = Some('n');
            rest = &rest[len..];
            continue;
        }
        out.push(c);
        before = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// How many bytes of the text the word takes at its start. The word is in small letters.
pub(super) fn starts(text: &str, word: &str) -> Option<usize> {
    let mut letters = word.chars().peekable();
    for (at, c) in text.char_indices() {
        if letters.peek().is_none() {
            return Some(at);
        }
        for small in c.to_lowercase() {
            if letters.next() != Some(small) {
                return None;
            }
        }
    }
    letters.peek().is_none().then_some(text.len())
}

/// Every id in a value.
pub(super) fn ids_in(value: &Value, found: &mut BTreeSet<Uuid>) {
    match value {
        Value::String(text) if text.len() == 36 => found.extend(Uuid::parse_str(text).ok()),
        Value::Array(list) => list.iter().for_each(|v| ids_in(v, found)),
        Value::Object(map) => map.values().for_each(|v| ids_in(v, found)),
        _ => {}
    }
}

/// Who did something, without a name.
fn by(actor: &Value, own: &HashSet<String>) -> Value {
    let Some(kind) = actor.get("kind").and_then(Value::as_str) else { return json!("staff") };
    if actor.get("id").and_then(Value::as_str).is_some_and(|id| own.contains(id)) {
        return json!("you");
    }
    json!(match kind {
        "key" => "a program",
        "harbor" | "system" => "Harbor",
        "member" | "person" => OTHER,
        _ => "staff",
    })
}

struct Found {
    held: &'static Held,
    rows: Vec<Map<String, Value>>,
}

/// The rows of one table that belong in the copy, with only the columns that may be there.
async fn rows(db: &mut PgConnection, h: &'static Held, ids: &[Uuid], own: &HashSet<String>) -> sqlx::Result<Vec<(Map<String, Value>, bool)>> {
    let of = if h.of.is_empty() { "false" } else { h.of };
    let see = if h.see.is_empty() { "false" } else { h.see };
    let mine = if h.mine.is_empty() { of } else { h.mine };
    let sql = format!("SELECT to_jsonb(t) AS row, coalesce(({mine}), false) AS mine FROM {} t WHERE ({of}) OR ({see}) ORDER BY 1", h.table);
    let mut out = Vec::new();
    for r in sqlx::query(fixed(sql)).bind(ids).fetch_all(db).await? {
        let mine: bool = r.get("mine");
        let Value::Object(mut row) = r.get::<Value, _>("row") else { continue };
        row.retain(|c, v| !v.is_null() && !has(h.secret, c) && !has(h.others, c) && (mine || has(h.also, c) || !(has(h.them, c) || has(h.free, c))));
        for (c, v) in row.iter_mut() {
            if has(h.staff, c) {
                *v = by(v, own);
            }
        }
        out.push((row, mine));
    }
    Ok(out)
}

/// Names and addresses of these people that nobody of `ids` has too.
async fn known_of(db: &mut PgConnection, who: &[Uuid], ids: &[Uuid]) -> sqlx::Result<Vec<String>> {
    let mut words: Vec<String> = sqlx::query_scalar(
        "WITH w AS (
           SELECT id AS person, unnest(ARRAY[first_name || ' ' || last_name, preferred_name || ' ' || last_name, last_name || ', ' || first_name]) AS word FROM people.person WHERE id = ANY($1) OR id = ANY($2)
           UNION SELECT person_id, unnest(ARRAY[value, line1]) FROM people.person_contact WHERE person_id = ANY($1) OR person_id = ANY($2))
         SELECT DISTINCT lower(btrim(word)) FROM w WHERE person = ANY($1) AND length(btrim(word)) >= 4
           AND lower(btrim(word)) NOT IN (SELECT lower(btrim(word)) FROM w WHERE person = ANY($2) AND word IS NOT NULL)",
    )
    .bind(who)
    .bind(ids)
    .fetch_all(db)
    .await?;
    words.sort_by_key(|w| std::cmp::Reverse(w.len()));
    Ok(words)
}

/// The single names of whoever a message about this person was sent to.
async fn called(db: &mut PgConnection, who: Uuid, ids: &[Uuid]) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT DISTINCT lower(w) FROM people.person p, unnest(ARRAY[p.first_name, p.preferred_name]) w WHERE p.id = $1 AND length(w) >= 2
           AND NOT EXISTS (SELECT 1 FROM people.person m WHERE m.id = ANY($2) AND lower(w) IN (lower(m.first_name), lower(m.preferred_name), lower(m.last_name)))",
    )
    .bind(who)
    .bind(ids)
    .fetch_all(db)
    .await
}

async fn gathered(db: &mut PgConnection, ids: &[Uuid], left_out: &HashSet<String>) -> anyhow::Result<Vec<Found>> {
    let own: HashSet<String> = ids.iter().map(Uuid::to_string).collect();
    let mut all = Vec::new();
    for h in held::all().filter(|h| h.is_about_a_person()) {
        let rows = rows(db, h, ids, &own).await?;
        if !rows.is_empty() {
            all.push((h, rows));
        }
    }
    // Everybody else these rows point at, and those they live with.
    let mut named = BTreeSet::new();
    all.iter().flat_map(|(_, rows)| rows).flat_map(|(row, _)| row.values()).for_each(|v| ids_in(v, &mut named));
    let others: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM people.person WHERE id = ANY($1) AND id <> ALL($2)
         UNION SELECT o.person_id FROM people.household_member o JOIN people.household_member m ON m.household_id = o.household_id WHERE m.person_id = ANY($2) AND o.person_id <> ALL($2)
         UNION SELECT unnest(ARRAY[from_person_id, to_person_id]) FROM people.relationship WHERE from_person_id = ANY($2) OR to_person_id = ANY($2)
         EXCEPT SELECT unnest($2)",
    )
    .bind(named.into_iter().collect::<Vec<_>>())
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let clean = Others { ids: others.iter().map(Uuid::to_string).collect(), words: known_of(db, &others, ids).await? };
    let mut out = Vec::new();
    for (held, rows) in all {
        let mut kept = Vec::new();
        for (row, mine) in rows {
            let to = row.get("person_id").and_then(Value::as_str).and_then(|id| Uuid::parse_str(id).ok()).filter(|_| !mine);
            let mut row = Value::Object(row);
            if let Some(id) = row.get("id").and_then(Value::as_str)
                && left_out.contains(&format!("{}:{id}", held.table))
            {
                for column in held.free.split_whitespace().filter(|c| row.get(c).is_some()).collect::<Vec<_>>() {
                    row[column] = json!("Left out, because it says something about another person");
                }
            }
            clean.clean(&mut row);
            if let Some(to) = to {
                Others { ids: HashSet::new(), words: called(db, to, ids).await? }.clean(&mut row);
            }
            if let Value::Object(row) = row {
                kept.push(row);
            }
        }
        out.push(Found { held, rows: kept });
    }
    Ok(out)
}

/// Free text staff wrote, to be read before the copy is given out.
#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct FreeText {
    /// Send it back in `leave_out` to keep the text out of the copy.
    pub key: String,
    /// What kind of text it is.
    pub what: String,
    pub text: String,
}

pub async fn texts(db: &mut PgConnection, person: Uuid) -> anyhow::Result<Vec<FreeText>> {
    let ids = ids(db, person).await?;
    let mut out = Vec::new();
    for h in held::all().filter(|h| h.is_about_a_person() && !h.free.is_empty()) {
        for (row, _) in rows(db, h, &ids, &HashSet::new()).await? {
            let Some(id) = row.get("id").and_then(Value::as_str) else { continue };
            let said: Vec<&str> = h.free.split_whitespace().filter_map(|c| row.get(c)?.as_str()).filter(|t| !t.is_empty()).collect();
            if !said.is_empty() {
                out.push(FreeText { key: format!("{}:{id}", h.table), what: h.what.into(), text: said.join("\n") });
            }
        }
    }
    Ok(out)
}

/// Who received something about them, and where it came from.
async fn went(db: &mut PgConnection, ids: &[Uuid]) -> sqlx::Result<(Vec<String>, Vec<String>)> {
    let to = sqlx::query_scalar(
        "SELECT DISTINCT what FROM (
           SELECT 'Payment provider: ' || m.provider AS what FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1)
           UNION ALL SELECT 'Payment provider: ' || p.provider FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = ANY($1) AND p.provider IS NOT NULL
           UNION ALL SELECT 'Sender of messages: ' || a.name FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id WHERE m.person_id = ANY($1) AND m.sent_at IS NOT NULL
           UNION ALL SELECT 'Employer: ' || c.name FROM people.company_employee e JOIN people.company c ON c.id = e.company_id WHERE e.person_id = ANY($1)
           UNION ALL SELECT 'Connected program: ' || w.name || ' (told what happened, by id)' FROM platform.webhook_endpoint w WHERE w.switched_off_at IS NULL) x ORDER BY 1",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let from = sqlx::query_scalar(
        "SELECT DISTINCT what FROM (
           SELECT 'The system before: ' || system AS what FROM people.person_external_ref WHERE person_id = ANY($1)
           UNION ALL SELECT 'An import from: ' || source FROM platform.import_record WHERE file = 'people' AND target_id = ANY($1)
           UNION ALL SELECT 'The list of an employer: ' || c.name FROM people.company_employee e JOIN people.company c ON c.id = e.company_id WHERE e.person_id = ANY($1)) x ORDER BY 1",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    Ok((to, from))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `postal_code` as `Postal code`.
fn title(column: &str) -> String {
    let text = column.trim_end_matches("_id").replace('_', " ");
    let mut letters = text.chars();
    letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn readable(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(yes) => if *yes { "Yes" } else { "No" }.into(),
        Value::Array(list) => list.iter().map(readable).collect::<Vec<_>>().join(", "),
        Value::Object(map) => map.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| format!("{}: {}", title(k), readable(v))).collect::<Vec<_>>().join("; "),
        other => other.to_string(),
    }
}

/// How long the rows of a table are kept, in a sentence.
fn kept(h: &Held) -> &'static str {
    match h.end {
        End::Books(..) => "As long as the club has to keep its books.",
        End::Papers => "For the years the club chose for papers of this kind.",
        End::Log => "The line stays. What it says about you goes when you are erased.",
        _ => "Until you are erased, or until the club deletes it.",
    }
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;max-width:60rem;margin:2rem auto;padding:0 1rem;color:#1b1f24;background:#fff}h1{font-size:1.75rem}h2{margin-top:2.5rem;border-top:1px solid #d5d9de;padding-top:1.5rem}h3{font-size:1rem;margin:1.5rem 0 .25rem}dl{display:grid;grid-template-columns:12rem 1fr;gap:.125rem 1rem;margin:.5rem 0;padding:.5rem 0;border-bottom:1px solid #e8eaed}dt{color:#5a6472}dd{margin:0;overflow-wrap:anywhere}p{max-width:42rem}@media(max-width:40rem){dl{grid-template-columns:1fr}}";

fn summary(name: &str, made: &str, found: &[Found], files: &[String], to: &[String], from: &[String]) -> String {
    let mut out = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Your data</title><style>{STYLE}</style></head><body>\
         <h1>Your data</h1><p>This is what is held about {} in Harbor, as it was on {made}. The folder <b>data</b> has the same for a program to read.</p>\
         <p>What says something about other people is left out. Where a record names one, it says \"{OTHER}\". Names of staff are left out too.</p>\
         <h2>Your rights</h2><p>You can ask the club to correct or erase your data, or to keep it and not use it. You can object to how it is used, take a consent back at any time, and complain to the data protection authority of your country.</p>",
        escaped(name)
    );
    let list = |out: &mut String, heading: &str, items: &[String], none: &str| {
        let _ = write!(out, "<h2>{heading}</h2>");
        if items.is_empty() {
            let _ = write!(out, "<p>{none}</p>");
        } else {
            let _ = write!(out, "<ul>{}</ul>", items.iter().map(|i| format!("<li>{}</li>", escaped(i))).collect::<String>());
        }
    };
    list(&mut out, "Who received something about you", to, "Harbor sent nothing about you to another company.");
    list(&mut out, "Where it came from", from, "From you, or from staff of the club.");
    let _ = write!(
        out,
        "<h2>Decisions by a program</h2><p>Nothing here rates you. A door can stay shut by itself when a bill is open or a paper is missing. Staff can overrule it.</p>"
    );
    for purpose in PURPOSES {
        let part: Vec<&Found> = found.iter().filter(|f| f.held.purpose == *purpose).collect();
        if part.is_empty() {
            continue;
        }
        let _ = write!(out, "<h2>{}</h2><p>{}.</p>", purpose.title(), purpose.why());
        for f in part {
            let _ = write!(out, "<h3>{}</h3><p>{}</p>", f.held.what, kept(f.held));
            for row in &f.rows {
                out.push_str("<dl>");
                let shown = |c: &str, v: &Value| c != "id" && c != "version" && !v.as_str().is_some_and(|t| Uuid::parse_str(t).is_ok());
                for (column, value) in row.iter().filter(|(c, v)| shown(c.as_str(), v)) {
                    let _ = write!(out, "<dt>{}</dt><dd>{}</dd>", escaped(&title(column)), escaped(&readable(value)));
                }
                out.push_str("</dl>");
            }
        }
    }
    list(&mut out, "Files in this folder", files, "None.");
    let copies: Vec<String> = stores::STORES
        .iter()
        .filter(|s| s.place.is_empty() || matches!(s.purpose, Purpose::Messages | Purpose::Moving))
        .map(|s| format!("{}. Kept: {}.", s.what, s.kept))
        .collect();
    list(&mut out, "Copies and logs that are not in this folder", &copies, "None.");
    out.push_str("</body></html>\n");
    out
}

/// Everything that is held about one person, and how many rows it is.
pub async fn folder(app: &App, person: Uuid, left_out: &HashSet<String>) -> anyhow::Result<(Folder, i64)> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let ids = ids(&mut tx, person).await?;
    let found = gathered(&mut tx, &ids, left_out).await?;
    let (to, from) = went(&mut tx, &ids).await?;
    let (name, made): (String, String) = sqlx::query_as(
        "SELECT first_name || ' ' || last_name, to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI') || ' UTC' FROM people.person WHERE id = $1",
    )
    .bind(ids.first())
    .fetch_one(&mut *tx)
    .await?;
    let files: Vec<(Uuid, String, String)> = sqlx::query_as(
        "WITH f AS (
           SELECT id, 'papers/' AS place, 'application/pdf' AS kind, object_key FROM documents.document WHERE person_id = ANY($1) AND object_key IS NOT NULL
           UNION ALL SELECT id, 'files/', content_type, object_key FROM documents.attachment WHERE person_id = ANY($1) AND cleared_at IS NULL
           UNION ALL SELECT person_id, 'photo/', content_type, object_key FROM people.person_photo WHERE person_id = ANY($1))
         SELECT id, place || id || CASE kind WHEN 'application/pdf' THEN '.pdf' WHEN 'image/png' THEN '.png' WHEN 'image/webp' THEN '.webp' ELSE '.jpg' END, object_key FROM f ORDER BY 2",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    drop(tx);
    let mut folder = Folder::new();
    let mut lost = Vec::new();
    for (id, name, key) in files {
        match documents::stored(app, id, &key).await? {
            Some(bytes) => drop(folder.insert(name, bytes)),
            None => {
                tracing::error!(file = %id, "a file of a person's copy is missing");
                lost.push(format!("{name} is missing in the storage. Ask the club about it."));
            }
        }
    }
    let names: Vec<String> = folder.keys().cloned().chain(lost).collect();
    folder.insert("Your data.html".into(), summary(&name, &made, &found, &names, &to, &from).into_bytes());
    let mut about = BTreeMap::new();
    let mut total = 0;
    for f in &found {
        total += f.rows.len() as i64;
        folder.insert(format!("data/{}.json", f.held.table), serde_json::to_vec_pretty(&f.rows)?);
        about.insert(f.held.table, json!({ "what": f.held.what, "purpose": f.held.purpose.why(), "kept": kept(f.held), "rows": f.rows.len() }));
    }
    let about = json!({ "made": made, "received_by": to, "came_from": from, "tables": about });
    folder.insert("data/about.json".into(), serde_json::to_vec_pretty(&about)?);
    Ok((folder, total))
}

/// Which columns point at a person, for the test that nothing is missing from the list.
pub async fn pointers(db: &mut PgConnection) -> crate::error::Result<Vec<(String, String)>> {
    pointing_at(db, "people.person").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_others_are_taken_out_and_nothing_else() {
        let others = Others { ids: HashSet::from(["0190".into()]), words: vec!["dana saltmarsh".into(), "ana".into()] };
        let mut row = json!({ "a": "DANA Saltmarsh and Dana Saltmarshes", "b": ["0190", { "c": "Ana, banana, ANA" }], "n": 1 });
        others.clean(&mut row);
        assert_eq!(row, json!({ "a": "another person and Dana Saltmarshes", "b": [OTHER, { "c": "another person, banana, another person" }], "n": 1 }));
        // A capital that is two small letters long, and a text that ends inside a word.
        assert_eq!(without("\u{130}ya and Iy", "\u{69}\u{307}ya"), "another person and Iy");
        assert_eq!(without("dan", "dana"), "dan");
    }
}
