//! Amounts in another currency than their club's. Such a column is easily wrong in an export, and Harbor would
//! bill what it says, so a person looks at it before anything is loaded.

use std::collections::{BTreeMap, HashMap};

use harbor_core::check::Checked;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::Links;
use crate::change::audit;
use crate::error::{Error, Problem, Result};

/// Rows of one file and club in a currency that is not the club's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct OtherCurrency {
    /// The file without its ending. `clubs` when the files give the club itself another currency than Harbor has.
    pub file: String,
    pub club: String,
    /// What the club charges in.
    pub club_currency: String,
    pub currency: String,
    pub rows: i64,
    /// All of it in a sentence.
    pub text: String,
}

impl OtherCurrency {
    fn new(file: &str, club: &str, club_currency: &str, currency: &str, rows: i64) -> Self {
        let text = match (file, rows) {
            ("clubs", _) => format!("{club} is in {currency} in these files, and in {club_currency} in Harbor."),
            (_, 1) => format!("1 row of {file}.csv at {club} is in {currency}. The club charges in {club_currency}."),
            _ => format!("{rows} rows of {file}.csv at {club} are in {currency}. The club charges in {club_currency}."),
        };
        Self { file: file.into(), club: club.into(), club_currency: club_currency.into(), currency: currency.into(), rows, text }
    }
}

struct Club {
    id: Option<Uuid>,
    name: String,
    currency: String,
}

const WITH_MONEY: [&str; 4] = ["memberships", "invoices", "payments", "balances"];

/// What the files hold in other currencies. A club that already has some of the same in that currency is not asked about again.
pub(super) async fn look(db: &mut PgConnection, checked: &Checked, links: &Links, by_itself: bool) -> Result<Vec<OtherCurrency>> {
    let ids: HashMap<&str, Uuid> = links.0.get("clubs").into_iter().flatten().map(|(key, id)| (key.as_str(), *id)).collect();
    let here: Vec<(Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT c.id, c.name, c.currency::text, EXISTS (SELECT 1 FROM platform.import_record r
           WHERE r.source = $2 AND r.file = 'clubs' AND r.target_id = c.id AND r.target_version = c.version)
         FROM platform.club c WHERE c.id = ANY($1)",
    )
    .bind(ids.values().copied().collect::<Vec<_>>())
    .bind(&checked.source)
    .fetch_all(&mut *db)
    .await?;
    let here: HashMap<Uuid, (String, String, bool)> = here.into_iter().map(|(id, name, currency, follows)| (id, (name, currency, follows))).collect();
    let mut clubs: HashMap<&str, Club> = HashMap::new();
    for (key, id) in &ids {
        if let Some((name, currency, _)) = here.get(id) {
            clubs.insert(key, Club { id: Some(*id), name: name.clone(), currency: currency.clone() });
        }
    }
    let mut found = Vec::new();
    for row in checked.files.iter().filter(|f| f.spec.name == "clubs").flat_map(|f| &f.rows) {
        let Some(says) = row.text("currency") else { continue };
        let known = ids.get(row.id.as_str()).and_then(|id| here.get(id).map(|h| (*id, h)));
        let Some((id, (name, currency, follows))) = known else {
            clubs.insert(&row.id, Club { id: None, name: row.text("name").unwrap_or(&row.id).into(), currency: says.into() });
            continue;
        };
        // A delivery leaves a club alone that was changed in Harbor. Somebody who loads files can replace it.
        if says != currency && (*follows || !by_itself) {
            found.push(OtherCurrency::new("clubs", name, currency, says, 1));
        }
        if *follows {
            clubs.insert(&row.id, Club { id: Some(id), name: name.clone(), currency: says.into() });
        }
    }
    let mut other: BTreeMap<(&str, &str, &str), i64> = BTreeMap::new();
    for file in checked.files.iter().filter(|f| WITH_MONEY.contains(&f.spec.name)) {
        for row in &file.rows {
            let (Some(club), Some(currency)) = (row.text("club_id"), row.text("currency")) else { continue };
            if clubs.get(club).is_some_and(|c| c.currency != currency) {
                *other.entry((file.spec.name, club, currency)).or_default() += 1;
            }
        }
    }
    for ((file, club, currency), rows) in other {
        let club = &clubs[club];
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM billing.account a WHERE a.club_id = $1 AND a.currency = $2
               AND ($3 <> 'memberships' OR EXISTS (SELECT 1 FROM memberships.membership m WHERE m.account_id = a.id)))",
        )
        .bind(club.id)
        .bind(currency)
        .bind(file)
        .fetch_one(&mut *db)
        .await?;
        if !known {
            found.push(OtherCurrency::new(file, &club.name, &club.currency, currency, rows));
        }
    }
    Ok(found)
}

/// Refuses a load that somebody still has to look at, or writes down who said that the currencies are right.
pub(super) async fn settle(db: &mut PgConnection, batch: Uuid, right: bool, actor: &Value) -> Result<()> {
    let asked: Option<Value> = sqlx::query_scalar("SELECT other_currency FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&mut *db).await?;
    let asked: Vec<OtherCurrency> = asked.map(serde_json::from_value).transpose()?.unwrap_or_default();
    if asked.is_empty() {
        return Ok(());
    }
    if !right {
        let found: Vec<&str> = asked.iter().map(|o| o.text.as_str()).collect();
        let detail = format!("{} Look at the import under Move data, and say there that it is right or send other files. Nothing was loaded.", found.join(" "));
        return Err(Error::Told(Box::new(Problem {
            kind: "other_currency".into(),
            status: 409,
            detail,
            field: Some("currencies_right".into()),
            blocked_by: None,
        })));
    }
    sqlx::query("UPDATE platform.import_batch SET other_currency = '[]' WHERE id = $1").bind(batch).execute(&mut *db).await?;
    audit(db, actor, "import.other_currency", ("import", batch), None, None, Some(json!({ "currencies": asked }))).await
}
