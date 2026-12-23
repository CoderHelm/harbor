//! Everything changed in Harbor since a switch, and seeing it arrive in the current system after going back.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, SecondsFormat, Utc};
use harbor_core::check::{Checked, Folder, Row};
use harbor_core::format::{self, FILES, Kind};
use harbor_core::money;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{classes, owner};
use crate::db::fixed;
use crate::error::{Error, Result};
use crate::schedule::outside::{self, Ref};
use crate::{export, imports, memberships};

/// Rows by file and id, each column as the text of an export. Money is in the smallest unit.
pub type Snapshot = BTreeMap<String, BTreeMap<String, Map<String, Value>>>;

/// What a turn covers.
pub enum Scope {
    Club(Uuid),
    /// Some people, for what they hold at this club.
    People(Uuid, Vec<Uuid>),
    Classes(Uuid, Vec<Uuid>),
}

/// Not a file of an export: what was changed on memberships beside their rows.
pub const MEMBERSHIP_CHANGES: &str = "membership_changes";

/// Not a file of an export either: open bills of payers whose balance does not go along.
pub const DEBTS: &str = "debts";

const BALANCES: &str = "SELECT coalesce(o.id, a.id)::text AS id, a.person_id::text, a.club_id::text, l.sum::text AS amount, a.currency::text, coalesce(o.as_of, platform.today(a.club_id))::text AS as_of
    FROM billing.account a LEFT JOIN billing.opening_balance o ON o.account_id = a.id
    CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS sum FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable') l
    WHERE a.person_id IS NOT NULL AND (o.id IS NOT NULL OR l.sum <> 0)";

/// Everything in scope now. Rows of an earlier snapshot are read again even when they have left the scope
/// since, such as a member who changed to another club, because leaving is not the same as being removed.
pub async fn snapshot(db: &mut PgConnection, scope: &Scope, source: &str, before: Option<&Snapshot>) -> Result<Snapshot> {
    // People who came before their club have a turn of their own.
    let (club, all, people): (Uuid, bool, Vec<Uuid>) = match scope {
        Scope::Club(club) => {
            let sql = "SELECT person_id FROM platform.club_people($1) x JOIN people.person p ON p.id = x.person_id
                       WHERE (p.home_club_id = $1 OR p.home_club_id IS NULL) AND NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = p.id AND h.club_id = $1 AND h.ended_at IS NULL)";
            (*club, true, sqlx::query_scalar(sql).bind(club).fetch_all(&mut *db).await?)
        }
        Scope::People(club, people) => (*club, false, people.clone()),
        Scope::Classes(club, activities) => {
            let mut out = Snapshot::new();
            add_classes(db, &mut out, *club, Some(activities), before).await?;
            return Ok(out);
        }
    };
    let accounts: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT a.id, a.person_id, a.club_id FROM billing.account a WHERE a.club_id = $1 AND a.person_id IS NOT NULL
         AND CASE WHEN $3 THEN NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = $1 AND h.ended_at IS NULL) ELSE a.person_id = ANY($2) END",
    )
    .bind(club)
    .bind(&people)
    .bind(all)
    .fetch_all(&mut *db)
    .await?;
    let pays: BTreeSet<String> = accounts.iter().map(|(_, p, c)| format!("{p} {c}")).collect();
    let memberships: Vec<(Uuid, Uuid)> = sqlx::query_as("SELECT id, plan_id FROM memberships.membership WHERE account_id = ANY($1)")
        .bind(accounts.iter().map(|a| a.0).collect::<Vec<_>>())
        .fetch_all(&mut *db)
        .await?;
    // What belongs to a person and to no club goes with their home club. Somebody who changed clubs since then may have a new note too.
    let were: Vec<Uuid> = before.and_then(|b| b.get("people")).into_iter().flat_map(|r| r.keys()).filter_map(|id| id.parse().ok()).collect();
    let people: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM people.person WHERE id = ANY($1) AND (home_club_id = $2 OR home_club_id IS NULL) OR id = ANY($3)")
            .bind(&people)
            .bind(club)
            .bind(were)
            .fetch_all(&mut *db)
            .await?;
    let texts = |ids: &mut dyn Iterator<Item = Uuid>| ids.map(|i| i.to_string()).collect::<Vec<_>>();
    let people = texts(&mut people.iter().copied());
    let plans = texts(&mut memberships.iter().map(|m| m.1));
    let memberships = texts(&mut memberships.iter().map(|m| m.0));
    let clubs = texts(&mut all.then_some(club).into_iter());
    let pays: Vec<String> = pays.into_iter().collect();
    let mut out = Snapshot::new();
    for file in FILES.iter().filter(|f| classes::kind(f.name).is_none()) {
        let (condition, within) = match file.name {
            "clubs" => ("q.id = ANY($1)", &clubs),
            "plans" => ("q.id = ANY($1)", &plans),
            "people" => ("q.id = ANY($1)", &people),
            "households" => ("q.primary_person_id = ANY($1)", &people),
            "relationships" => ("q.to_person_id = ANY($1)", &people),
            "old_ids" => ("q.person_id = ANY($1) AND q.system <> $2", &people),
            "memberships" => ("q.id = ANY($1)", &memberships),
            "membership_people" | "freezes" | "price_changes" => ("q.membership_id = ANY($1)", &memberships),
            "payment_methods" | "invoices" | "payments" => ("q.payer_person_id || ' ' || q.club_id = ANY($1)", &pays),
            "balances" => ("q.person_id || ' ' || q.club_id = ANY($1)", &pays),
            _ => ("q.person_id = ANY($1)", &people),
        };
        let query = if file.name == "balances" { BALANCES } else { export::query(file.name) };
        let seen: Vec<&String> = before.and_then(|b| b.get(file.name)).into_iter().flat_map(|r| r.keys()).collect();
        let sql = format!("SELECT q.id, to_jsonb(q) FROM ({query}) q WHERE ({condition} OR q.id = ANY($3)) AND $2 <> ''");
        let rows: Vec<(String, Value)> = sqlx::query_as(fixed(sql)).bind(within).bind(source).bind(seen).fetch_all(&mut *db).await?;
        let rows = rows.into_iter().filter_map(|(id, v)| if let Value::Object(m) = v { Some((id, m)) } else { None });
        out.insert(file.name.into(), rows.collect());
    }
    if all {
        add_classes(db, &mut out, club, None, before).await?;
    }
    Ok(out)
}

/// The weekly times, and the classes and bookings since two months ago. Without `activities` it is every
/// type of class that is not run apart from the club.
async fn add_classes(db: &mut PgConnection, out: &mut Snapshot, club: Uuid, activities: Option<&[Uuid]>, before: Option<&Snapshot>) -> Result<()> {
    const MINE: &str = "x.club_id = $1 AND (x.activity_id = ANY($2) OR $2::uuid[] IS NULL AND NOT EXISTS (SELECT 1 FROM platform.run_by r
        WHERE r.club_id = $1 AND r.area = 'classes' AND r.activity_id = x.activity_id AND r.runner = 'here'))";
    // A class Harbor made from a weekly time, which nobody booked or changed, says nothing new.
    let session = format!(
        "{MINE} AND x.starts_at > now() - interval '60 days' AND NOT ($3 AND x.pattern_id IS NOT NULL AND NOT x.by_hand AND x.state = 'published' AND x.taken + x.waiting = 0
           AND NOT EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'session' AND e.record_id = x.id))"
    );
    for (file, sql) in [
        ("class_series", format!("SELECT x.id::text FROM bookings.pattern x WHERE {MINE} AND $3 IS NOT NULL")),
        ("class_sessions", format!("SELECT x.id::text FROM bookings.session x WHERE {session}")),
        ("class_bookings", format!("SELECT b.id::text FROM bookings.booking b JOIN bookings.session x ON x.id = b.session_id WHERE {session}")),
    ] {
        let mut ids: Vec<String> = sqlx::query_scalar(fixed(sql)).bind(club).bind(activities).bind(before.is_some()).fetch_all(&mut *db).await?;
        ids.extend(before.and_then(|b| b.get(file)).into_iter().flat_map(|r| r.keys().cloned()));
        let rows: Vec<(String, Value)> = sqlx::query_as(fixed(format!("SELECT q.id, to_jsonb(q) FROM ({}) q WHERE q.id = ANY($1)", export::query(file))))
            .bind(ids)
            .fetch_all(&mut *db)
            .await?;
        let rows = rows.into_iter().filter_map(|(id, v)| if let Value::Object(m) = v { Some((id, m)) } else { None });
        out.insert(file.into(), rows.collect());
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub file: String,
    pub id: String,
    pub kind: &'static str,
    /// The columns that changed, as they were. All of them for a row that was removed.
    pub before: Map<String, Value>,
    /// The whole row now. Empty for a row that was removed.
    pub after: Map<String, Value>,
}

/// Days the current system billed itself are no news to it, so they do not count as a change.
pub async fn known_there(db: &mut PgConnection, before: &mut Snapshot, now: &Snapshot) -> Result<()> {
    let Some(was) = before.get_mut("memberships") else { return Ok(()) };
    let theirs: Vec<String> = sqlx::query_scalar(
        "SELECT m.id::text FROM memberships.membership m WHERE m.id = ANY($1::uuid[])
         AND EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.last_day = m.billed_through AND d.billed_by <> 'harbor')",
    )
    .bind(was.keys().cloned().collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    for id in theirs {
        let through = now.get("memberships").and_then(|m| m.get(&id)).and_then(|m| m.get("billed_through"));
        if let (Some(row), Some(through)) = (was.get_mut(&id), through) {
            row.insert("billed_through".into(), through.clone());
        }
    }
    Ok(())
}

pub fn diff(before: &Snapshot, now: &Snapshot) -> Vec<Change> {
    let none = BTreeMap::new();
    let mut out = Vec::new();
    for file in FILES.iter().map(|f| f.name) {
        let (old, new) = (before.get(file).unwrap_or(&none), now.get(file).unwrap_or(&none));
        let change = |id: &str, kind, before, after| Change { file: file.into(), id: id.into(), kind, before, after };
        for (id, row) in new {
            match old.get(id) {
                None => out.push(change(id, "added", Map::new(), row.clone())),
                Some(was) => {
                    // The day of a balance is not a change of the balance.
                    let changed: Map<String, Value> =
                        was.iter().filter(|(c, v)| c.as_str() != "as_of" && row.get(*c) != Some(*v)).map(|(c, v)| (c.clone(), v.clone())).collect();
                    if !changed.is_empty() {
                        out.push(change(id, "changed", changed, row.clone()));
                    }
                }
            }
        }
        out.extend(old.iter().filter(|(id, _)| !new.contains_key(*id)).map(|(id, was)| change(id, "removed", was.clone(), Map::new())));
    }
    out
}

/// The memberships among these that the current system runs again.
async fn given_back(db: &mut PgConnection, now: &Snapshot) -> Result<Vec<Uuid>> {
    let ids: Vec<Uuid> = now.get("memberships").into_iter().flat_map(|r| r.keys()).filter_map(|id| id.parse().ok()).collect();
    // One that was moved to a club Harbor still runs stays as it is.
    Ok(sqlx::query_scalar(
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         WHERE m.id = ANY($1) AND platform.runner(m.club_id, 'memberships', a.person_id) = 'there'",
    )
    .bind(ids)
    .fetch_all(db)
    .await?)
}

/// Changes to memberships that no row of an export shows, such as one planned for next month.
pub async fn beyond_the_rows(db: &mut PgConnection, now: &Snapshot) -> Result<Vec<Change>> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT membership_id FROM memberships.membership_start WHERE membership_id = ANY($1)")
        .bind(given_back(db, now).await?)
        .fetch_all(&mut *db)
        .await?;
    let made = memberships::reading::beyond_the_rows(db, &ids).await?;
    Ok(made
        .into_iter()
        .filter_map(|b| {
            let e = b.entry;
            let after = json!({ "person_id": b.holder, "what": e.title, "says": e.text, "on": e.on, "reason": e.reason, "again": b.again });
            Some(Change { file: MEMBERSHIP_CHANGES.into(), id: e.id.to_string(), kind: "added", before: Map::new(), after: after.as_object()?.clone() })
        })
        .collect())
}

/// What is still open on bills Harbor made since the switch to companies, and to anybody who pays for these people without
/// being one of them. It is owed to one system only, so a person says to which.
pub async fn owed_from_outside(db: &mut PgConnection, turn: Uuid) -> Result<Vec<Change>> {
    let rows: Vec<(Uuid, i64, Value)> = sqlx::query_as(
        "SELECT x.id, x.minor, jsonb_strip_nulls(jsonb_build_object('person_id', x.person_id, 'payer', x.name, 'bill', x.bill, 'currency', x.currency)) FROM (
           SELECT i.id, i.prefix || i.number AS bill, i.currency::text AS currency, a.person_id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') AS name,
             least(i.open_minor, (SELECT sum(l.net_minor + l.tax_minor) FROM billing.invoice_line l WHERE l.invoice_id = i.id AND (t.what = 'club' OR l.person_id = ANY(g.people)
               OR (l.person_id IS NULL AND l.membership_id IS NULL)
               OR EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account o ON o.id = m.account_id WHERE m.id = l.membership_id AND (o.person_id = ANY(g.people)
                 OR EXISTS (SELECT 1 FROM memberships.membership_person c WHERE c.membership_id = m.id AND c.person_id = ANY(g.people)))))))::bigint AS minor
           FROM platform.move_turn t JOIN platform.move v ON v.id = t.move_id
           CROSS JOIN LATERAL (SELECT ARRAY(SELECT person_id FROM platform.person_here WHERE turn_id = t.id) AS people) g
           JOIN billing.invoice_standing i ON i.club_id = v.club_id AND i.created_at >= t.switched_at AND i.open_minor > 0 JOIN billing.account a ON a.id = i.account_id
           LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
           WHERE t.id = $1 AND (t.what = 'club' AND a.person_id IS NULL OR t.what = 'people' AND (a.person_id = ANY(g.people)) IS NOT TRUE
             AND NOT platform.may_charge(i.club_id, a.person_id) AND a.id IN (SELECT account_id FROM platform.pays_for(i.club_id, g.people)))) x
         WHERE x.minor > 0 ORDER BY x.id",
    )
    .bind(turn)
    .fetch_all(db)
    .await?;
    let one = |(id, minor, about): (Uuid, i64, Value)| {
        let mut after = about.as_object().cloned().unwrap_or_default();
        after.insert("amount".into(), minor.into());
        Change { file: DEBTS.into(), id: id.to_string(), kind: "added", before: Map::new(), after }
    };
    Ok(rows.into_iter().map(one).collect())
}

/// Keeps the changes of a turn. Doing it twice keeps them once.
pub async fn keep(db: &mut PgConnection, move_id: Uuid, turn: Uuid, source: &str, changes: &[Change], now: &Snapshot) -> Result<()> {
    let payer = |membership: Option<&Value>| {
        let row = now.get("memberships").and_then(|m| m.get(membership?.as_str()?));
        row.and_then(|r| r.get("payer_person_id")).cloned()
    };
    let rows: Vec<Value> = changes
        .iter()
        .map(|c| {
            let row = if c.after.is_empty() { &c.before } else { &c.after };
            let person = match c.file.as_str() {
                "people" => Some(json!(c.id)),
                "freezes" | "price_changes" => payer(row.get("membership_id")),
                _ => ["person_id", "payer_person_id", "to_person_id", "primary_person_id"].iter().find_map(|k| row.get(*k)).cloned(),
            };
            json!({ "file": c.file, "id": c.id, "kind": c.kind, "person": person, "before": c.before, "after": c.after })
        })
        .collect();
    for chunk in rows.chunks(1_000) {
        sqlx::query(
            "INSERT INTO platform.move_change (id, move_id, turn_id, file, harbor_id, source_key, kind, person_id, before, after)
             SELECT gen_random_uuid(), $1, $2, r.file, r.id, i.source_key, r.kind, r.person, r.before, r.after
             FROM jsonb_to_recordset($4) r(file text, id uuid, kind text, person uuid, before jsonb, after jsonb)
             LEFT JOIN platform.import_record i ON i.source = $3 AND i.file = r.file AND i.target_id = r.id
             ON CONFLICT (turn_id, file, harbor_id) DO UPDATE SET kind = excluded.kind, before = excluded.before, after = excluded.after",
        )
        .bind(move_id)
        .bind(turn)
        .bind(source)
        .bind(Value::Array(chunk.to_vec()))
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// From here on the current system is in charge again, so what is in Harbor counts as loaded from it.
pub async fn hand_over(db: &mut PgConnection, turn: Uuid, source: &str, scope: &Scope, now: &Snapshot) -> Result<()> {
    imports::follow(db).await?;
    match scope {
        Scope::Club(club) => classes::give_back(db, *club, None).await?,
        Scope::Classes(club, activities) => classes::give_back(db, *club, Some(activities)).await?,
        Scope::People(..) => {}
    }
    let ids = given_back(db, now).await?;
    sqlx::query("SELECT memberships.give_back($1, $2)").bind(turn).bind(ids).execute(&mut *db).await?;
    let balances: Vec<Value> = now.get("balances").into_iter().flat_map(|b| b.values()).cloned().map(Value::Object).collect();
    // The ledger already holds every line. This only moves the point the next import counts from.
    sqlx::query(
        "INSERT INTO billing.opening_balance AS t (id, account_id, amount_minor, as_of)
         SELECT r.id, a.id, r.amount::bigint, platform.today(r.club_id) FROM jsonb_to_recordset($1) r(id uuid, person_id uuid, club_id uuid, currency text, amount text)
         JOIN billing.account a ON a.person_id = r.person_id AND a.club_id = r.club_id AND a.currency = r.currency
         ON CONFLICT (id) DO UPDATE SET amount_minor = excluded.amount_minor WHERE t.amount_minor <> excluded.amount_minor",
    )
    .bind(Value::Array(balances))
    .execute(&mut *db)
    .await?;
    for file in FILES {
        let ids: Vec<Uuid> = now.get(file.name).into_iter().flat_map(|r| r.keys()).filter_map(|id| id.parse().ok()).collect();
        let table = imports::table(file.name);
        sqlx::query(fixed(format!(
            "UPDATE platform.import_record r SET target_version = t.version FROM {table} t
             WHERE t.id = r.target_id AND r.source = $1 AND r.file = $2 AND t.id = ANY($3) AND r.target_version <> t.version"
        )))
        .bind(source)
        .bind(file.name)
        .bind(ids)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
struct Live {
    id: Uuid,
    file: String,
    harbor_id: Uuid,
    source_key: Option<String>,
    kind: String,
    before: Value,
    after: Value,
    state: String,
}

impl Live {
    /// Added in Harbor, and not known in the current system so far.
    fn waits(&self) -> bool {
        self.kind == "added" && self.source_key.is_none() && self.state != "theirs"
    }
}

/// Changes made in Harbor that a later export has to show before that export counts for them.
pub struct Open {
    by: HashMap<(String, String), Live>,
    /// Keys in the current system of what is in Harbor.
    keys: HashMap<Uuid, String>,
}

pub enum Merge {
    /// The export has it now, or its own value was chosen.
    Take { change: Uuid },
    /// Harbor's values stay in these columns.
    Keep { columns: Vec<(String, Value)>, tell: Option<String> },
    /// Harbor no longer has this row.
    Leave,
}

fn column(file: &str, name: &str) -> Option<Kind> {
    format::file(file)?.columns.iter().find(|c| c.name == name).map(|c| c.kind)
}

fn moment(text: &str) -> String {
    DateTime::parse_from_rfc3339(text).map_or_else(|_| text.into(), |t| t.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Micros, true))
}

fn plain(value: Option<&Value>, kind: Kind) -> Option<String> {
    let text = match value? {
        Value::Null => return None,
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    };
    Some(match kind {
        Kind::Timestamp => moment(&text),
        Kind::AnyOf(_) => {
            let mut words: Vec<&str> = text.split(' ').collect();
            words.sort_unstable();
            words.join(" ")
        }
        _ => text,
    })
}

/// What an empty value stands for, so that leaving it out and writing it are the same.
fn usual(file: &str, column: &str) -> Option<&'static str> {
    match (file, column) {
        ("people", "status") => Some("active"),
        ("plans", "people_covered") => Some("1"),
        (_, "is_primary" | "is_default") => Some("false"),
        ("household_members", "role") => Some("other"),
        ("membership_people", "role") => Some("holder"),
        ("class_sessions", "state") => Some("open"),
        ("class_bookings", "late") => Some("false"),
        _ => None,
    }
}

/// The columns by which a row added in both systems is seen to be the same one.
fn natural(file: &str) -> &'static [&'static str] {
    match file {
        "people" => &["first_name", "last_name", "birth_date"],
        "old_ids" => &["system", "value"],
        "contacts" => &["person_id", "kind", "value", "line1"],
        "emergency_contacts" => &["person_id", "phone"],
        "households" => &["primary_person_id"],
        "household_members" => &["household_id", "person_id"],
        "relationships" => &["from_person_id", "to_person_id", "kind"],
        "plans" => &["name"],
        "memberships" => &["payer_person_id", "club_id", "plan_id", "starts_on"],
        "membership_people" => &["membership_id", "person_id"],
        "freezes" | "price_changes" => &["membership_id", "starts_on"],
        "payment_methods" => &["provider", "token_ref"],
        "payments" => &["provider", "payment_ref"],
        "balances" => &["person_id", "club_id", "currency"],
        "notes" => &["person_id", "body"],
        "class_series" => &["class_type_id", "club_id", "weekdays", "at_time"],
        "class_sessions" => &["class_type_id", "club_id", "starts_at"],
        "class_bookings" => &["session_id", "person_id"],
        _ => &[],
    }
}

impl Open {
    pub async fn read(db: &mut PgConnection, source: &str) -> Result<Self> {
        let live: Vec<Live> = sqlx::query_as(
            "SELECT c.id, c.file, c.harbor_id, c.source_key, c.kind, c.before, c.after, c.state FROM platform.move_change c JOIN platform.move m ON m.id = c.move_id
             WHERE m.source = $1 AND m.state = 'preparing' AND c.state <> 'entered' ORDER BY c.id",
        )
        .bind(source)
        .fetch_all(&mut *db)
        .await?;
        let mut keys = HashMap::new();
        if !live.is_empty() {
            let all: Vec<(Uuid, String)> =
                sqlx::query_as("SELECT target_id, source_key FROM platform.import_record WHERE source = $1").bind(source).fetch_all(db).await?;
            keys.extend(all);
        }
        // An added row with no key yet waits under its Harbor id, which no export holds.
        let by = live.into_iter().map(|l| ((l.file.clone(), l.source_key.clone().unwrap_or_else(|| l.harbor_id.to_string())), l)).collect();
        Ok(Self { by, keys })
    }

    pub fn is_empty(&self) -> bool {
        self.by.is_empty()
    }

    /// Whether a new row may be something that was added in Harbor, typed in there with other days.
    pub fn may_be(&self, file: &str, values: &Value) -> bool {
        let by: &[&str] = match file {
            "memberships" => &["payer_person_id", "club_id", "plan_id"],
            "freezes" => &["membership_id"],
            _ => return false,
        };
        self.by.values().any(|l| l.file == file && l.waits() && l.state == "open" && by.iter().all(|c| l.after.get(*c) == values.get(*c)))
    }

    /// Harbor's value of a column, with ids as the current system writes them.
    fn ours(&self, l: &Live, name: &str, kind: Kind) -> Option<String> {
        let text = plain(l.after.get(name), kind)?;
        if matches!(kind, Kind::Ref(_)) { Some(text.parse().ok().and_then(|id: Uuid| self.keys.get(&id).cloned()).unwrap_or(text)) } else { Some(text) }
    }

    pub fn merge(&self, file: &str, row: &Row) -> Option<Merge> {
        let l = self.by.get(&(file.to_string(), row.id.clone()))?;
        if l.state == "theirs" {
            return Some(Merge::Take { change: l.id });
        }
        if l.kind == "removed" {
            return Some(Merge::Leave);
        }
        let added = l.kind == "added";
        let names: Vec<&String> = if added { l.after.as_object() } else { l.before.as_object() }.into_iter().flat_map(|m| m.keys()).collect();
        let mut columns = Vec::new();
        for name in names.into_iter().filter(|n| !matches!(n.as_str(), "id" | "as_of")) {
            let Some(kind) = column(file, name) else { continue };
            let theirs = plain(row.values.get(name), kind);
            if added && theirs.is_none() {
                continue;
            }
            let ours = self.ours(l, name, kind);
            let usual = usual(file, name).map(String::from);
            if theirs.or(usual.clone()) != ours.clone().or(usual) {
                columns.push((name.clone(), typed(ours, kind)));
            }
        }
        if columns.is_empty() {
            return Some(Merge::Take { change: l.id });
        }
        let named = columns.iter().map(|c| c.0.replace('_', " ")).collect::<Vec<_>>().join(", ");
        let tell = (l.state == "open").then(|| format!("Changed in Harbor while it ran this club, and not in this export: {named}. Harbor's value was kept."));
        Some(Merge::Keep { columns, tell })
    }

    /// Finds rows added in Harbor that somebody has typed into the current system since, so they are not added twice.
    pub async fn adopt(&mut self, db: &mut PgConnection, checked: &Checked, batch: Uuid) -> Result<Vec<(&'static str, String, Uuid)>> {
        let mut out = Vec::new();
        for f in &checked.files {
            let (file, by) = (f.spec.name, natural(f.spec.name));
            let waiting: Vec<Live> = self.by.values().filter(|l| l.file == file && l.waits()).cloned().collect();
            if waiting.is_empty() || by.is_empty() {
                continue;
            }
            let known: BTreeSet<String> = owner::ids(db, &checked.source, file).await?.into_keys().collect();
            let mut rows: HashMap<Vec<Option<String>>, Vec<&Row>> = HashMap::new();
            let lower = |v: Option<String>| v.map(|v| v.to_lowercase());
            for r in f.rows.iter().filter(|r| !known.contains(&r.id)) {
                let key = by.iter().map(|c| lower(column(file, c).and_then(|k| plain(r.values.get(*c), k)))).collect();
                rows.entry(key).or_default().push(r);
            }
            for l in waiting {
                let key: Vec<Option<String>> = by.iter().map(|c| lower(column(file, c).and_then(|k| self.ours(&l, c, k)))).collect();
                // Two people can share a name. Without a birth date a person has to say who is who.
                if file == "people" && key.iter().any(Option::is_none) {
                    continue;
                }
                let Some([row]) = rows.get(&key).map(Vec::as_slice) else { continue };
                pair(db, &checked.source, file, &row.id, l.harbor_id, batch).await?;
                sqlx::query("UPDATE platform.move_change SET source_key = $2, version = version + 1 WHERE id = $1")
                    .bind(l.id)
                    .bind(&row.id)
                    .execute(&mut *db)
                    .await?;
                self.keys.insert(l.harbor_id, row.id.clone());
                self.by.remove(&(file.to_string(), l.harbor_id.to_string()));
                self.by.insert((file.to_string(), row.id.clone()), Live { source_key: Some(row.id.clone()), ..l.clone() });
                out.push((file, row.id.clone(), l.harbor_id));
            }
        }
        Ok(out)
    }

    /// Rows that were removed in Harbor and are gone from a complete export too.
    pub async fn seen_gone(&self, db: &mut PgConnection, checked: &Checked) -> Result<()> {
        for f in &checked.files {
            let there: BTreeSet<&str> = f.rows.iter().map(|r| r.id.as_str()).collect();
            let gone = self.by.values().filter(|l| l.file == f.spec.name && l.kind == "removed" && !l.source_key.as_deref().is_some_and(|k| there.contains(k)));
            entered(db, &gone.map(|l| l.id).collect::<Vec<_>>()).await?;
        }
        Ok(())
    }
}

fn typed(text: Option<String>, kind: Kind) -> Value {
    let Some(text) = text else { return Value::Null };
    match kind {
        Kind::Money | Kind::Count => text.parse::<i64>().map_or(Value::Null, Value::from),
        Kind::Bool => json!(text == "true"),
        Kind::AnyOf(_) => json!(text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>()),
        _ => json!(text),
    }
}

pub async fn entered(db: &mut PgConnection, changes: &[Uuid]) -> Result<()> {
    if !changes.is_empty() {
        sqlx::query("UPDATE platform.move_change SET state = 'entered', settled_at = now(), version = version + 1 WHERE id = ANY($1) AND state <> 'entered'")
            .bind(changes)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// Takes out something that was added in Harbor, because the current system counts and does not have it. Whom it is about, or
/// who pays, is held already.
pub async fn take_out(db: &mut PgConnection, turn: Uuid, club: Uuid, file: &str, id: Uuid, actor: &Value) -> Result<()> {
    imports::follow(db).await?;
    let sql = match file {
        "freezes" => return take_out_freeze(db, turn, id).await,
        "memberships" => {
            sqlx::query(
                "UPDATE platform.move_change SET state = 'theirs', actor = $3, settled_at = now(), version = version + 1
                 WHERE turn_id = $1 AND file IN ('membership_people', 'freezes') AND kind = 'added' AND after ->> 'membership_id' = $2::text AND state IN ('open', 'harbor')",
            )
            .bind(turn)
            .bind(id)
            .bind(actor)
            .execute(&mut *db)
            .await?;
            "UPDATE memberships.membership SET state = 'ended', ends_on = starts_on, void_from = starts_on, next_on = NULL, version = version + 1, updated_at = now() WHERE id = $1"
        }
        "membership_people" => "DELETE FROM memberships.membership_person WHERE id = $1",
        "emergency_contacts" => "DELETE FROM people.emergency_contact WHERE id = $1",
        "contacts" => "UPDATE people.person_contact SET ended_at = now(), version = version + 1, updated_at = now() WHERE id = $1 AND ended_at IS NULL",
        "household_members" => {
            "UPDATE people.household_member SET left_on = greatest(joined_on, platform.today(NULL)), version = version + 1, updated_at = now() WHERE id = $1 AND left_on IS NULL"
        }
        "relationships" => {
            still_apart(db, id).await?;
            // No rights from this moment, whatever the day says.
            "UPDATE people.relationship SET rights = '{}', ends_on = greatest(platform.today(NULL) - 1, starts_on), version = version + 1, updated_at = now()
             WHERE id = $1 AND rights <> '{}' AND (ends_on IS NULL OR ends_on >= platform.today(NULL))"
        }
        "payment_methods" => {
            "UPDATE billing.payment_method SET ended_at = now(), is_default = false, version = version + 1, updated_at = now() WHERE id = $1 AND ended_at IS NULL"
        }
        "balances" => {
            let row: Value = sqlx::query_scalar(
                "SELECT jsonb_build_array(jsonb_build_object('id', o.id, 'person_id', a.person_id, 'club_id', a.club_id, 'currency', a.currency, 'amount', 0, 'as_of', platform.today(a.club_id), 'actor', $2::jsonb))
                 FROM billing.opening_balance o JOIN billing.account a ON a.id = o.account_id WHERE o.id = $1",
            )
            .bind(id)
            .bind(actor)
            .fetch_one(&mut *db)
            .await?;
            for sql in imports::statements(file) {
                sqlx::query(*sql).bind(&row).execute(&mut *db).await?;
            }
            return Ok(());
        }
        _ => {
            let Some(kind) = classes::kind(file).filter(|_| !classes::once(file)) else {
                return Err(Error::invalid("state", "Harbor cannot take this out again. Type it in there, or say that it is only in Harbor."));
            };
            crate::schedule::lock_schedule(db, club).await?;
            return outside::gone(db, &classes::quiet(actor), kind, id).await;
        }
    };
    sqlx::query(sql).bind(id).execute(db).await?;
    Ok(())
}

/// Two records made one also made one of their ties to the same person, and nobody can tell any more which rights came from
/// which. So one that is empty already is not taken out as long as another of the same two stands.
async fn still_apart(db: &mut PgConnection, id: Uuid) -> Result<()> {
    let stands: Option<(String, String, String)> = sqlx::query_as(
        "SELECT f.first_name || ' ' || f.last_name, t.first_name || ' ' || t.last_name, people.tie_here(k) FROM people.relationship g
         JOIN people.relationship k ON k.from_person_id = g.from_person_id AND k.to_person_id = g.to_person_id AND k.kind = g.kind AND k.id <> g.id AND k.rights <> '{}'
           AND (k.ends_on IS NULL OR k.ends_on >= platform.today(NULL))
         JOIN people.person f ON f.id = g.from_person_id JOIN people.person t ON t.id = g.to_person_id WHERE g.id = $1 AND g.rights = '{}' LIMIT 1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    let Some((from, to, here)) = stands else { return Ok(()) };
    let how = if ["nothing", "settle"].contains(&here.as_str()) {
        "Your current system has that one. If it has a line of its own here, choose Keep theirs on it. If it allows too much there, change or end it there. Load the next export, and then choose Only in Harbor on this line."
    } else {
        "End that one under Household on the page of either, and then choose Keep theirs here again."
    };
    Err(Error::conflict(format!("{from} still has a right over {to} that this one may have become part of. {how}")))
}

/// Without the freeze the membership is active, unless another one holds it.
async fn take_out_freeze(db: &mut PgConnection, turn: Uuid, id: Uuid) -> Result<()> {
    let of: Option<Uuid> =
        sqlx::query_scalar("DELETE FROM memberships.membership_freeze WHERE id = $1 RETURNING membership_id").bind(id).fetch_optional(&mut *db).await?;
    let state: Option<String> = sqlx::query_scalar(
        "UPDATE memberships.membership m SET next_on = NULL, updated_at = now(), state = CASE WHEN m.state = 'frozen' AND NOT EXISTS (
           SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= c.today AND (f.ends_on IS NULL OR f.ends_on >= c.today)) THEN 'active' ELSE m.state END
         FROM (SELECT id, (now() AT TIME ZONE time_zone)::date AS today FROM platform.club) c WHERE c.id = m.club_id AND m.id = $1 RETURNING m.state",
    )
    .bind(of)
    .fetch_optional(&mut *db)
    .await?;
    if state.as_deref() == Some("active") {
        // That it stood frozen was this freeze, so it is no change of its own any more.
        sqlx::query(
            "UPDATE platform.move_change SET before = before - 'state', after = after - 'state', version = version + 1,
               state = CASE WHEN before - 'state' = '{}' THEN 'theirs' ELSE state END, settled_at = CASE WHEN before - 'state' = '{}' THEN now() ELSE settled_at END
             WHERE turn_id = $1 AND file = 'memberships' AND harbor_id = $2 AND kind = 'changed' AND after ->> 'state' = 'frozen' AND state IN ('open', 'harbor')",
        )
        .bind(turn)
        .bind(of)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Says that a row of the current system and one in Harbor are the same.
pub async fn pair(db: &mut PgConnection, source: &str, file: &str, key: &str, target: Uuid, batch: Uuid) -> Result<()> {
    let table = imports::table(file);
    let made = sqlx::query(fixed(format!(
        "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
         SELECT $1, $2, $3, '', t.id, t.version, $5 FROM {table} t WHERE t.id = $4 ON CONFLICT (source, file, source_key) DO NOTHING"
    )))
    .bind(source)
    .bind(file)
    .bind(key)
    .bind(target)
    .bind(batch)
    .execute(&mut *db)
    .await?;
    if made.rows_affected() == 0 {
        return Err(Error::invalid("source_key", format!("{key} already belongs to somebody else in Harbor.")));
    }
    if let Some(kind) = classes::kind(file) {
        outside::link(db, kind, Ref { system: source, value: key }, target).await?;
    }
    Ok(())
}

/// The changed rows in the import format, under the current system's own keys where it has them.
pub async fn folder(db: &mut PgConnection, turn: Uuid, source: &str) -> Result<Folder> {
    let keys: HashMap<String, String> = sqlx::query_as("SELECT target_id::text, source_key FROM platform.import_record WHERE source = $1")
        .bind(source)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
    let rows: Vec<(String, Uuid, Value)> =
        sqlx::query_as("SELECT file, harbor_id, after FROM platform.move_change WHERE turn_id = $1 AND kind <> 'removed' ORDER BY file, harbor_id")
            .bind(turn)
            .fetch_all(db)
            .await?;
    let key = |id: &str| keys.get(id).cloned().unwrap_or_else(|| id.to_string());
    let mut out = Folder::from([(format::MANIFEST.to_string(), format::manifest(source).into_bytes())]);
    for file in FILES {
        let mut csv = csv::Writer::from_writer(Vec::new());
        let broken = |e: csv::Error| Error::Broken(e.into());
        csv.write_record(file.columns.iter().map(|c| c.name)).map_err(broken)?;
        let mut any = false;
        for (_, id, after) in rows.iter().filter(|r| r.0 == file.name) {
            any = true;
            let mut record = Vec::with_capacity(file.columns.len());
            for c in file.columns {
                let text = after.get(c.name).and_then(Value::as_str).unwrap_or_default();
                record.push(match c.kind {
                    _ if c.name == "id" => key(&id.to_string()),
                    Kind::Ref(_) if !text.is_empty() => key(text),
                    Kind::Money if !text.is_empty() => {
                        let minor = text.parse().map_err(|_| Error::Broken(anyhow::anyhow!("an amount could not be read")))?;
                        money::format(minor, after.get("currency").and_then(Value::as_str).unwrap_or_default())
                    }
                    _ => text.to_string(),
                });
            }
            csv.write_record(record).map_err(broken)?;
        }
        if any {
            out.insert(format!("{}.csv", file.name), csv.into_inner().map_err(|e| Error::Broken(anyhow::anyhow!("{e}")))?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(rows: &[(&str, &str, Value)]) -> Snapshot {
        let mut out = Snapshot::new();
        for (file, id, v) in rows {
            out.entry(file.to_string()).or_default().insert(id.to_string(), v.as_object().unwrap().clone());
        }
        out
    }

    #[test]
    fn added_changed_and_removed_rows_are_told_apart() {
        let was = snap(&[
            ("people", "a", json!({ "id": "a", "first_name": "Ada", "category": null })),
            ("people", "b", json!({ "id": "b", "first_name": "Ben", "category": null })),
            ("contacts", "c", json!({ "id": "c", "value": "1" })),
            ("balances", "d", json!({ "id": "d", "amount": "100", "as_of": "2030-01-01" })),
        ]);
        let now = snap(&[
            ("people", "a", json!({ "id": "a", "first_name": "Ada", "category": "staff" })),
            ("people", "b", json!({ "id": "b", "first_name": "Ben", "category": null })),
            ("contacts", "e", json!({ "id": "e", "value": "2" })),
            ("balances", "d", json!({ "id": "d", "amount": "100", "as_of": "2030-02-01" })),
        ]);
        let found = diff(&was, &now);
        assert_eq!(found.iter().map(|c| (c.id.as_str(), c.kind)).collect::<Vec<_>>(), [("a", "changed"), ("e", "added"), ("c", "removed")]);
        assert_eq!(found[0].before, *json!({ "category": null }).as_object().unwrap());
        assert_eq!(diff(&now, &now), []);
    }
}
