//! Where the income of a product goes and how it is taxed. Everything that posts or shows a price asks here.
//!
//! The nearest answer counts: what the club set for the product, then what the published product says,
//! then what the club usually does. Published words count only when they are a code from the lists.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::settings::{Club, ProductAccount};
use crate::catalog::{self, Shelf};
use crate::error::{Error, Result};

/// The kinds of products that have a price.
pub const SOLD: &[&str] = &["plan", "pack", "service", "fee", "retail"];

/// Who said how a product is booked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BookedFrom {
    Club,
    Product,
    Default,
}

/// What a person has to settle first. Nothing new is published while this is there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NotYet {
    /// The product says something that is not on the list.
    Account,
    /// The product has a tax category that the club does not have.
    Tax(String),
    /// Nothing is said, and nobody chose what the club usually does.
    Usual,
}

impl NotYet {
    /// `clubs` is one name, or a few of them as in a sentence.
    pub fn say(&self, clubs: &str) -> String {
        match self {
            Self::Account => "Choose an account.".into(),
            Self::Tax(code) => format!("There is no tax category with the code {code} at {clubs}. Add it under Billing, or choose another one."),
            Self::Usual => format!("Nobody has chosen the usual account and tax of {clubs}. Do that under Billing, or choose them for the product."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Booked {
    pub ledger_code: String,
    pub tax_category: String,
    pub from: BookedFrom,
    pub not_yet: Option<NotYet>,
}

/// What a club decided about its products.
#[derive(Clone)]
pub struct Choices {
    set: HashMap<Uuid, (String, String)>,
    usual: (String, String),
    chosen: bool,
    taxes: HashSet<String>,
    incomes: Arc<HashSet<String>>,
}

impl Choices {
    pub async fn of_clubs(db: &mut PgConnection, clubs: &[Uuid]) -> Result<HashMap<Uuid, Choices>> {
        let incomes: Vec<String> = sqlx::query_scalar("SELECT code FROM billing.ledger_account WHERE kind = 'income'").fetch_all(&mut *db).await?;
        let incomes = Arc::new(incomes.into_iter().collect::<HashSet<_>>());
        let begin = || Choices {
            set: HashMap::new(),
            usual: ("income".into(), "none".into()),
            chosen: false,
            taxes: HashSet::from(["none".to_string()]),
            incomes: incomes.clone(),
        };
        let mut out: HashMap<Uuid, Choices> = clubs.iter().map(|c| (*c, begin())).collect();
        let usual: Vec<(Uuid, String, String, bool)> = sqlx::query_as(
            "SELECT club_id, default_ledger_code, default_tax, default_chosen_at IS NOT NULL FROM billing.club_settings WHERE club_id = ANY($1)",
        )
        .bind(clubs)
        .fetch_all(&mut *db)
        .await?;
        for (club, code, tax, chosen) in usual {
            if let Some(c) = out.get_mut(&club) {
                (c.usual, c.chosen) = ((code, tax), chosen);
            }
        }
        let set: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
            "SELECT club_id, product_id, ledger_code, tax_category FROM billing.product_account WHERE club_id = ANY($1)
             UNION ALL SELECT club_id, plan_id, ledger_code, tax_category FROM billing.accounting_map WHERE club_id = ANY($1)",
        )
        .bind(clubs)
        .fetch_all(&mut *db)
        .await?;
        for (club, product, code, tax) in set {
            if let Some(c) = out.get_mut(&club) {
                c.set.insert(product, (code, tax));
            }
        }
        let taxes: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT club_id, code FROM billing.tax_category WHERE club_id = ANY($1)").bind(clubs).fetch_all(db).await?;
        for (club, code) in taxes {
            if let Some(c) = out.get_mut(&club) {
                c.taxes.insert(code);
            }
        }
        Ok(out)
    }

    /// The one answer, with what is published on this shelf.
    pub fn of(&self, shelf: &Shelf, product: Uuid) -> Booked {
        let booked = |(ledger_code, tax_category): (String, String), from, not_yet| Booked { ledger_code, tax_category, from, not_yet };
        if let Some(set) = self.set.get(&product) {
            return booked(set.clone(), BookedFrom::Club, None);
        }
        let not_yet = match shelf.account(product) {
            Some(said) if !self.incomes.contains(&said.account) => Some(NotYet::Account),
            Some(said) if !self.taxes.contains(&said.tax) => Some(NotYet::Tax(said.tax)),
            Some(said) => return booked((said.account, said.tax), BookedFrom::Product, None),
            None => (!self.chosen).then_some(NotYet::Usual),
        };
        booked(self.usual.clone(), BookedFrom::Default, not_yet)
    }
}

/// How one club books its products on a day.
pub struct Books {
    club: String,
    choices: Choices,
    shelf: Shelf,
    /// What booking fees are sold as, and what counts for them without that.
    pub fee_product: Option<Uuid>,
    fee: (String, String),
    /// How a run settled it when it was worked out.
    settled: HashMap<Uuid, (String, String)>,
}

impl Books {
    pub async fn read(db: &mut PgConnection, club: &Club, on: NaiveDate) -> Result<Books> {
        let choices = Choices::of_clubs(db, &[club.id]).await?.remove(&club.id).ok_or_else(|| Error::not_found("club"))?;
        let s = &club.settings;
        let mut books = Books {
            club: club.name.clone(),
            choices,
            shelf: catalog::for_booking(db, club.id, on).await?,
            fee_product: s.fee_product_id,
            fee: (s.fee_ledger_code.clone(), s.fee_tax.clone().unwrap_or_else(|| s.default_tax.clone())),
            settled: HashMap::new(),
        };
        // Until the club settled how that fee is booked, the account and tax for fees go on counting.
        books.fee_product = books.fee_product.filter(|p| books.of(*p).not_yet.is_none());
        Ok(books)
    }

    /// The same, but a product in this run is booked as it was shown to whoever started the run.
    pub async fn of_run(db: &mut PgConnection, club: &Club, on: NaiveDate, run: Uuid) -> Result<Books> {
        let rows: Vec<(Uuid, String, String)> =
            sqlx::query_as("SELECT product_id, ledger_code, tax_category FROM billing.run_booking WHERE run_id = $1").bind(run).fetch_all(&mut *db).await?;
        let mut books = Self::read(db, club, on).await?;
        books.settled = rows.into_iter().map(|(product, code, tax)| (product, (code, tax))).collect();
        Ok(books)
    }

    /// Everything the club sells today, and the plans somebody there still has.
    pub(super) async fn products(&self, db: &mut PgConnection) -> Result<Vec<ProductAccount>> {
        let mut all: Vec<(Uuid, String, String)> = Vec::new();
        for kind in SOLD {
            all.extend(self.shelf.all(kind).map(|v| (v.item_id, v.title.clone(), v.kind.clone())));
        }
        let shown: Vec<Uuid> = all.iter().map(|p| p.0).collect();
        let held: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT p.id, p.name FROM catalog.plan p WHERE p.id <> ALL($2) AND EXISTS (SELECT 1 FROM memberships.membership m WHERE m.plan_id = p.id AND m.club_id = $1 AND m.state <> 'ended')",
        )
        .bind(self.shelf.club)
        .bind(shown)
        .fetch_all(db)
        .await?;
        all.extend(held.into_iter().map(|(id, name)| (id, name, "plan".into())));
        all.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
        let row = |(product_id, product, kind)| {
            let Booked { ledger_code, tax_category, from, not_yet } = self.of(product_id);
            ProductAccount { product_id, product, kind, ledger_code, tax_category, from, not_yet: not_yet.map(|n| n.say(&self.club)) }
        };
        Ok(all.into_iter().map(row).collect())
    }

    /// Whether the club sells this in its shop today.
    pub fn in_shop(&self, product: Uuid) -> bool {
        self.shelf.all("retail").any(|p| p.item_id == product)
    }

    /// The account and the tax of a fee for a late cancel or a no show.
    pub fn fee(&self) -> (String, String) {
        match self.fee_product.map(|p| self.of(p)) {
            Some(Booked { ledger_code, tax_category, .. }) => (ledger_code, tax_category),
            None => self.fee.clone(),
        }
    }

    pub fn of(&self, product: Uuid) -> Booked {
        match self.settled.get(&product).cloned() {
            Some((ledger_code, tax_category)) => Booked { ledger_code, tax_category, from: BookedFrom::Product, not_yet: None },
            None => self.choices.of(&self.shelf, product),
        }
    }
}
