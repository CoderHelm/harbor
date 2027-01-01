//! What files would change of a membership that Harbor charges already. Like a new one it waits for a person, with
//! both sides beside each other, and until then Harbor goes on as it is. Where the system before still charges, the
//! files are followed and the change is only told.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDate;
use harbor_core::check::{Checked, Row};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::Links;
use super::twice::{Arrival, ArrivalChange, ArrivalNumbers, ArrivalPrice, Found, LaterPrice, Listed, Refusal, in_words};
use crate::error::Result;
use crate::memberships::words::amount;

/// A membership as it is in Harbor, with what Harbor knows of the plan and the payer in the files.
#[derive(sqlx::FromRow)]
struct Stands {
    number: String,
    id: Uuid,
    /// Harbor charges it, or would after the change.
    charged: bool,
    /// Harbor charges it now, and asks about days that files call paid.
    asks: bool,
    /// The last of the days that Harbor still has to bill as it is now.
    billed_first_to: Option<NaiveDate>,
    today: NaiveDate,
    club_id: Uuid,
    club: String,
    payer_id: Option<Uuid>,
    payer: Option<String>,
    people: Option<String>,
    plan_id: Uuid,
    plan: String,
    cadence: String,
    amount: i64,
    currency: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    ended: bool,
    billed_through: Option<NaiveDate>,
    later: Value,
    new_club: Option<String>,
    new_payer: Option<String>,
    new_plan: Option<String>,
    new_cadence: Option<String>,
    new_plan_kept: bool,
}

const CADENCE: &str = "This changes how often memberships would be charged. Say on the import that it should. Until then the plan stays as it is.";
const FOLLOWS: &str = "This changes a membership. Harbor does not charge it yet, so it follows the files.";
const CHANGE: &str = "This changes what Harbor charges for a membership. Say on the import that it should. Until then it stays as it is.";

/// The club, the payer and the plan of a row, where they are in Harbor.
type Places = (Option<Uuid>, Option<Uuid>, Option<Uuid>);

/// Which of the differences the rows of a file bring.
fn brought_by(file: &str, what: &str) -> bool {
    match file {
        "plans" => what == "cadence",
        "price_changes" => what == "later_prices",
        _ => what != "later_prices",
    }
}

fn day(d: Option<NaiveDate>) -> String {
    d.map_or("none".into(), |d| d.to_string())
}

impl Listed {
    /// Looks at rows of plans, memberships and prices for a time that are about to be written.
    pub async fn look_at(
        &self,
        db: &mut PgConnection,
        source: &str,
        batch: Option<Uuid>,
        links: &Links,
        file: &str,
        rows: &[(&Row, Option<Uuid>)],
    ) -> Result<Found> {
        match file {
            "memberships" => {
                let own: Vec<(&str, Option<Uuid>)> = rows.iter().map(|(r, id)| (r.id.as_str(), *id)).collect();
                let mut found = self.look(db, source, batch, links, &own).await?;
                let there: Vec<(String, Uuid)> =
                    own.iter().filter(|(number, _)| !found.refused.contains_key(*number)).filter_map(|(n, id)| Some((n.to_string(), (*id)?))).collect();
                for (d, charged) in self.differ(db, source, batch, links, &there, &found.billed, file).await? {
                    if d.also_paid.is_some() {
                        found.apart.insert(d.number.clone(), d.billed_here);
                    }
                    // Later prices are asked about with their own rows.
                    if d.differs.iter().any(|c| brought_by(file, &c.what)) {
                        self.say(&mut found, &d, charged, &[d.number.as_str()]);
                    }
                }
                Ok(found)
            }
            "plans" => {
                let mut found = Found::default();
                let there: Vec<Value> =
                    rows.iter().filter_map(|(r, id)| Some(json!({ "row": r.id, "id": (*id)?, "cadence": r.text("billing_cadence")? }))).collect();
                if there.is_empty() {
                    return Ok(found);
                }
                let on: Vec<(String, String, Uuid)> = sqlx::query_as(
                    "SELECT DISTINCT ON (m.id) r.row, coalesce(x.source_key, m.id::text), m.id FROM jsonb_to_recordset($1) r(\"row\" text, id uuid, cadence text)
                     JOIN catalog.plan p ON p.id = r.id AND p.billing_cadence <> r.cadence JOIN memberships.membership m ON m.plan_id = p.id AND m.state <> 'ended'
                     LEFT JOIN platform.import_record x ON x.source = $2 AND x.file = 'memberships' AND x.target_id = m.id ORDER BY m.id",
                )
                .bind(json!(there))
                .bind(source)
                .fetch_all(&mut *db)
                .await?;
                let plan_of: HashMap<&str, &str> = on.iter().map(|(row, number, _)| (number.as_str(), row.as_str())).collect();
                let there: Vec<(String, Uuid)> = on.iter().map(|(_, number, id)| (number.clone(), *id)).collect();
                let mut waits: HashMap<&str, usize> = HashMap::new();
                let mut follow: HashMap<&str, usize> = HashMap::new();
                for (d, charged) in self.differ(db, source, batch, links, &there, &HashMap::new(), file).await? {
                    if !charged && let Some(row) = plan_of.get(d.number.as_str()) {
                        *follow.entry(row).or_default() += 1;
                    }
                    if charged
                        && !self.agreed_to(&d)
                        && let Some(row) = plan_of.get(d.number.as_str())
                    {
                        *waits.entry(row).or_default() += 1;
                        found.waiting.push(self.asked(d));
                    }
                }
                let many = |n: usize| if n == 1 { "1 membership".to_string() } else { format!("{n} memberships") };
                for (row, n) in follow {
                    let message = format!("This changes how often {} would be charged. Harbor does not charge there yet, so it follows the files.", many(n));
                    found.told.insert(row.into(), (message, None));
                }
                for (row, n) in waits {
                    let who = many(n);
                    let message =
                        format!("This changes how often {who} would be charged. Say on this import that it should. Until then the plan stays as it is.");
                    found.refused.insert(row.into(), Refusal { column: "billing_cadence", message, kind: CADENCE });
                }
                Ok(found)
            }
            "price_changes" => {
                let mut found = Found::default();
                let mut by: HashMap<String, Vec<&str>> = HashMap::new();
                let mut there: HashMap<String, Uuid> = HashMap::new();
                for (row, _) in rows {
                    let Some(number) = row.text("membership_id").map(|m| self.stands_for(m).unwrap_or(m)) else { continue };
                    let Some(id) = links.find("memberships", number) else { continue };
                    by.entry(number.into()).or_default().push(&row.id);
                    there.insert(number.into(), id);
                }
                for (d, charged) in self.differ(db, source, batch, links, &there.into_iter().collect::<Vec<_>>(), &HashMap::new(), file).await? {
                    self.say(&mut found, &d, charged, by.get(&d.number).map(Vec::as_slice).unwrap_or_default());
                }
                Ok(found)
            }
            _ => Ok(Found::default()),
        }
    }

    /// Prices for a time that a complete export no longer has. Those that Harbor goes by stay until a person says otherwise.
    pub async fn look_at_gone(&self, db: &mut PgConnection, checked: &Checked, batch: Option<Uuid>, links: &Links) -> Result<(BTreeSet<String>, Found)> {
        let mut found = Found::default();
        let mut stay = BTreeSet::new();
        if !self.whole || self.later.is_empty() {
            return Ok((stay, found));
        }
        let kept: Vec<&str> = self.later.values().flatten().map(|l| l.0.as_str()).chain(self.unread.iter().map(String::as_str)).collect();
        let gone: Vec<(String, String, Uuid)> = sqlx::query_as(
            "SELECT r.source_key, coalesce(x.source_key, b.membership_id::text), b.membership_id FROM platform.import_record r JOIN memberships.brought_price b ON b.id = r.target_id
             LEFT JOIN platform.import_record x ON x.source = r.source AND x.file = 'memberships' AND x.target_id = b.membership_id
             WHERE r.source = $1 AND r.file = 'price_changes' AND r.gone_at IS NULL AND r.source_key <> ALL($2)",
        )
        .bind(&checked.source)
        .bind(kept)
        .fetch_all(&mut *db)
        .await?;
        let there: HashMap<String, Uuid> = gone.iter().map(|(_, number, id)| (number.clone(), *id)).collect();
        for (d, charged) in self.differ(db, &checked.source, batch, links, &there.into_iter().collect::<Vec<_>>(), &HashMap::new(), "price_changes").await? {
            let rows: Vec<&str> = gone.iter().filter(|g| g.1 == d.number).map(|g| g.0.as_str()).collect();
            if charged && !self.agreed_to(&d) {
                stay.extend(rows.iter().map(|r| r.to_string()));
            }
            self.say(&mut found, &d, charged, &rows);
        }
        Ok((stay, found))
    }

    /// Lets the rows wait, or tells what they change where Harbor does not charge.
    fn say(&self, found: &mut Found, d: &Arrival, charged: bool, rows: &[&str]) {
        if !charged {
            // The last billed day moves on with every bill of the other system, which is no news.
            if d.differs.iter().any(|c| c.what != "billed_through") {
                let message =
                    format!("This changes the membership of {}: {}. Harbor does not charge it yet, so it follows the files.", d.person, in_words(&d.differs));
                found.told.extend(rows.iter().take(1).map(|r| (r.to_string(), (message.clone(), Some(FOLLOWS)))));
            }
            return;
        }
        if self.agreed_to(d) {
            return;
        }
        let d = self.asked(d.clone());
        let mut message = format!(
            "This changes what Harbor charges for {}: {}. Say on this import that it should. Until then it stays as it is.",
            d.person,
            in_words(&d.differs)
        );
        if let Some(day) = d.billed_first_to {
            message = format!(
                "This changes what Harbor charges for {}: {}. Somebody said that the days up to {day} are billed at the price Harbor has now. Send the files again once they are billed, and say yes to it then.",
                d.person,
                in_words(&d.differs)
            );
        }
        if let Some(days) = &d.also_paid {
            message += &format!(" The files also call it paid up to {}. That is asked on its own.", days.now);
        }
        if !d.changed.is_empty() {
            message = format!("Somebody answered for this before it changed: {}. {message}", in_words(&d.changed));
        }
        found.refused.extend(rows.iter().map(|r| (r.to_string(), Refusal { column: column(&d), message: message.clone(), kind: CHANGE })));
        found.waiting.push(d);
    }

    /// A person said yes to exactly this. What was written of it since no longer differs. The last billed day counts only where the yes
    /// is about it.
    fn agreed_to(&self, d: &Arrival) -> bool {
        if d.billed_first_to.is_some() {
            return false;
        }
        let days = d.differs.iter().any(|c| c.what == "billed_through");
        let shown = |was: &Arrival| d.since(was).iter().all(|c| !days && c.what == "billed_through") && d.differs.iter().all(|c| was.differs.contains(c));
        // The prices for a time that came with a new membership were shown with it.
        let with_it =
            || d.differs.iter().all(|c| c.what == "later_prices") && self.said.get(&d.number).is_some_and(|s| !s.same && s.of.later_prices == d.later_prices);
        self.agreed.get(&d.number).is_some_and(shown) || with_it()
    }

    fn asked(&self, mut d: Arrival) -> Arrival {
        if let Some(was) = self.agreed.get(&d.number) {
            d.changed = d.since(was);
        }
        d
    }

    /// The memberships that would be different after these files, as they would be, and whether Harbor charges them.
    #[allow(clippy::too_many_arguments)]
    async fn differ(
        &self,
        db: &mut PgConnection,
        source: &str,
        batch: Option<Uuid>,
        links: &Links,
        there: &[(String, Uuid)],
        billed: &HashMap<String, NaiveDate>,
        file: &str,
    ) -> Result<Vec<(Arrival, bool)>> {
        if there.is_empty() {
            return Ok(Vec::new());
        }
        let ids = |number: &str| {
            let b = self.rows.get(number)?;
            Some((links.find("clubs", &b.club), links.find("people", &b.payer), links.find("plans", &b.plan)))
        };
        let told: Vec<Value> = there
            .iter()
            .map(|(number, id)| {
                let (club, payer, plan) = ids(number).unwrap_or_default();
                json!({ "number": number, "id": id, "club_id": club, "payer": payer, "plan_id": plan })
            })
            .collect();
        let all: Vec<Stands> = sqlx::query_as(
            "SELECT r.number, m.id, m.club_id, c.name AS club, platform.today(m.club_id) AS today, a.person_id AS payer_id, p.id AS plan_id, p.name AS plan, p.billing_cadence AS cadence,
               platform.billed_by_harbor(m.club_id, a.person_id) OR r.club_id IS NOT NULL AND platform.billed_by_harbor(r.club_id, r.payer) AS charged,
               platform.billed_by_harbor(m.club_id, a.person_id) AND platform.harbor_began(m.club_id, a.person_id) AS asks,
               billing.at_old_prices_to(m.id) AS billed_first_to,
               (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id) AS payer,
               (SELECT string_agg(h.first_name || ' ' || h.last_name, ', ' ORDER BY h.id) FROM memberships.membership_person o JOIN people.person h ON h.id = o.person_id
                 WHERE o.membership_id = m.id AND (o.ends_on IS NULL OR o.ends_on >= platform.today(m.club_id))) AS people,
               coalesce((SELECT amount_minor FROM memberships.membership_price_line WHERE membership_id = m.id AND NOT for_a_while
                 ORDER BY reason = 'imported' AND NOT EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id) DESC, starts_on DESC LIMIT 1), 0) AS amount,
               a.currency::text AS currency, m.starts_on, m.ends_on, m.state = 'ended' AS ended, m.billed_through,
               coalesce((SELECT jsonb_agg(jsonb_build_object('key', x.source_key, 'starts_on', b.starts_on, 'ends_on', b.ends_on, 'amount_minor', b.amount_minor))
                 FROM memberships.brought_price b LEFT JOIN platform.import_record x ON x.source = $3 AND x.file = 'price_changes' AND x.target_id = b.id WHERE b.membership_id = m.id), '[]') AS later,
               (SELECT name FROM platform.club WHERE id = r.club_id) AS new_club, (SELECT first_name || ' ' || last_name FROM people.person WHERE id = r.payer) AS new_payer,
               n.name AS new_plan, n.billing_cadence AS new_cadence,
               -- A plan that was changed in Harbor stays as it is there. Any other one becomes what the files say.
               coalesce((SELECT i.target_version IS DISTINCT FROM n.version FROM platform.import_record i WHERE i.source = $3 AND i.file = 'plans' AND i.target_id = n.id LIMIT 1), true) AS new_plan_kept
             FROM jsonb_to_recordset($1) r(number text, id uuid, club_id uuid, payer uuid, plan_id uuid) JOIN memberships.membership m ON m.id = r.id JOIN platform.club c ON c.id = m.club_id
             JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan p ON p.id = m.plan_id LEFT JOIN catalog.plan n ON n.id = coalesce(r.plan_id, m.plan_id)
             -- One that came with this same import was looked at as a new one.
             WHERE NOT EXISTS (SELECT 1 FROM platform.import_record i JOIN platform.import_batch b ON b.id = i.batch_id
               WHERE i.target_id = m.id AND i.file = 'memberships' AND b.id = $2 AND m.version = 1 AND m.created_at >= b.created_at) ORDER BY r.number",
        )
        .bind(json!(told))
        .bind(batch)
        .bind(source)
        .fetch_all(db)
        .await?;
        let plans: HashMap<Uuid, &String> = self.names.keys().filter(|k| k.0 == "plans").filter_map(|k| Some((links.find("plans", &k.1)?, &k.1))).collect();
        let mut out = Vec::new();
        for s in all {
            let to = ids(&s.number);
            let d = self.as_it_would_be(&s, to, billed.get(&s.number).copied(), &plans)?;
            if d.differs.iter().any(|c| brought_by(file, &c.what)) || file == "memberships" && d.also_paid.is_some() {
                out.push((d, s.charged));
            }
        }
        out.sort_by_key(|(d, _)| self.rows.get(&d.number).map(|b| b.at));
        Ok(out)
    }

    fn as_it_would_be(&self, s: &Stands, to: Option<Places>, billed: Option<NaiveDate>, plans: &HashMap<Uuid, &String>) -> Result<Arrival> {
        let b = self.rows.get(&s.number);
        // A company or somebody whose record was cleared has no name here.
        let payer = s.payer.clone().unwrap_or_default();
        let current = |l: &LaterPrice| l.ends_on.is_none_or(|e| e >= s.today);
        let (mut was, mut stay) = (Vec::new(), Vec::new());
        let own: HashSet<&str> = self.later.get(&s.number).into_iter().flatten().map(|l| l.0.as_str()).collect();
        for l in s.later.as_array().into_iter().flatten() {
            let price: LaterPrice = serde_json::from_value(l.clone())?;
            let key = l["key"].as_str();
            // A complete export takes back what it no longer has. A part of one says nothing about the rest.
            let gone = self.whole && !self.later.is_empty() && key.is_some_and(|k| !self.unread.contains(k));
            if !gone && key.is_none_or(|k| !own.contains(k)) {
                stay.push(price.clone());
            }
            was.push(price);
        }
        let mut later: Vec<LaterPrice> = self.later.get(&s.number).into_iter().flatten().map(|l| l.1.clone()).chain(stay).collect();
        for list in [&mut was, &mut later] {
            list.retain(|l| current(l));
            list.sort();
            list.dedup();
        }

        let mut d = match b {
            Some(b) => {
                let ours = s.new_cadence.clone().filter(|_| s.new_plan_kept || !self.names.contains_key(&("cadence", b.plan.clone())));
                let mut d = self.arrival(&s.number, b, &ours.unwrap_or_else(|| self.name("cadence", &b.plan)));
                if !self.names.contains_key(&("plans", b.plan.clone())) {
                    d.plan = s.new_plan.clone().unwrap_or(d.plan);
                }
                if !self.names.contains_key(&("people", b.payer.clone())) {
                    d.payer = s.new_payer.clone().unwrap_or(d.payer);
                }
                d.billed_through = billed.or(b.billed);
                d
            }
            // Only its plan or a price for a time is in these files.
            None => {
                let cadence = plans.get(&s.plan_id).filter(|_| !s.new_plan_kept).map_or_else(|| s.cadence.clone(), |p| self.name("cadence", p));
                Arrival {
                    number: s.number.clone(),
                    plan: s.plan.clone(),
                    amount_minor: s.amount,
                    currency: s.currency.clone(),
                    cadence,
                    starts_on: s.starts_on,
                    ends_on: s.ends_on,
                    billed_through: s.billed_through,
                    payer: payer.clone(),
                    numbers: ArrivalNumbers {
                        club: s.club_id.to_string(),
                        payer: s.payer_id.map(|p| p.to_string()).unwrap_or_default(),
                        plan: s.plan_id.to_string(),
                        people: Vec::new(),
                    },
                    ..Arrival::default()
                }
            }
        };
        if d.person.is_empty() || b.is_some_and(|b| b.people.iter().any(|p| !self.names.contains_key(&("people", p.clone())))) {
            d.person = s.people.clone().unwrap_or_else(|| payer.clone());
        }
        d.membership_id = Some(s.id);
        d.later_prices = later;
        d.was = Some(ArrivalPrice { amount_minor: s.amount, currency: s.currency.clone(), cadence: s.cadence.clone() });

        let later = |list: &[LaterPrice], currency: &str| match list {
            [] => "none".to_string(),
            all => all
                .iter()
                .map(|p| format!("{} from {}{}", amount(p.amount_minor, currency), p.starts_on, p.ends_on.map(|e| format!(" to {e}")).unwrap_or_default()))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let moved = |to: Option<Option<Uuid>>, from: Option<Uuid>| to.is_some_and(|to| to != from);
        let ended = b.map_or(s.ended, |b| b.ended);
        // Harbor charges nobody for one that has ended, before and after.
        if s.ended && ended {
            return Ok(d);
        }
        // An earlier last day only makes Harbor charge less, so it is followed.
        let longer = s.ended && !ended || s.ends_on.is_some_and(|e| d.ends_on.is_none_or(|n| n > e));
        let club = b.map(|b| s.new_club.clone().unwrap_or_else(|| self.name("clubs", &b.club))).unwrap_or_default();
        let all = [
            ("price", (s.amount, &s.currency) != (d.amount_minor, &d.currency), amount(s.amount, &s.currency), amount(d.amount_minor, &d.currency)),
            ("cadence", s.cadence != d.cadence, s.cadence.clone(), d.cadence.clone()),
            ("later_prices", was != d.later_prices, later(&was, &s.currency), later(&d.later_prices, &d.currency)),
            ("plan", moved(to.map(|t| t.2), Some(s.plan_id)), s.plan.clone(), d.plan.clone()),
            ("payer", moved(to.map(|t| t.1), s.payer_id), payer, d.payer.clone()),
            ("club", moved(to.map(|t| t.0), Some(s.club_id)), s.club.clone(), club),
            ("starts_on", s.starts_on != d.starts_on, s.starts_on.to_string(), d.starts_on.to_string()),
            ("ends_on", longer, day(s.ends_on), day(d.ends_on)),
            // Of one that takes a new number the later last billed day stays, as whoever said so was told.
            (
                "billed_through",
                s.billed_through != d.billed_through && !self.said.get(&s.number).is_some_and(|a| a.same),
                day(s.billed_through),
                day(d.billed_through),
            ),
        ];
        d.differs = all.into_iter().filter(|c| c.1).map(|(what, _, before, now)| ArrivalChange { what: what.into(), before, now }).collect();
        // A yes to another price is no answer about days that the files call paid.
        let days = |c: &ArrivalChange| c.what == "billed_through";
        if s.asks && d.billed_through > s.billed_through && d.differs.iter().any(days) && !d.differs.iter().all(days) {
            d.also_paid = d.differs.extract_if(.., |c| days(c)).next();
            d.billed_here = s.billed_through;
        }
        if s.asks && !d.differs.iter().all(days) {
            d.billed_first_to = s.billed_first_to;
        }
        Ok(d)
    }
}

/// The column the reason belongs to.
fn column(d: &Arrival) -> &'static str {
    match d.differs.first().map(|c| c.what.as_str()) {
        Some("price" | "later_prices") => "amount",
        Some("plan" | "cadence") => "plan_id",
        Some("payer") => "payer_person_id",
        Some("club") => "club_id",
        Some("starts_on") => "starts_on",
        Some("ends_on") => "ends_on",
        _ => "billed_through",
    }
}
