//! What files would change of a membership that Harbor charges already. Like a new one it waits for a person, with
//! both sides beside each other, and until then Harbor goes on as it is. Where the system before still charges, the
//! files are followed and the change is only told.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDate;
use harbor_core::check::{Checked, Row};
use harbor_core::shares::{Part, Pays, share};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::twice::{
    Arrival, ArrivalChange, ArrivalNumbers, ArrivalPayer, ArrivalPrice, Found, LaterPrice, Listed, PaidPart, Refusal, in_words, percent, ppm, shared_in_words,
};
use super::{Links, prices};
use crate::db::fixed;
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
    /// Another system had it, and nothing in Harbor says until when that system billed it.
    #[sqlx(skip)]
    nobody_said: bool,
    today: NaiveDate,
    club_id: Uuid,
    club: String,
    payer_id: Option<Uuid>,
    payer: Option<String>,
    /// Their number in the files.
    payer_number: Option<String>,
    people: Option<String>,
    member_id: Option<Uuid>,
    plan_id: Uuid,
    plan: String,
    cadence: String,
    amount: i64,
    currency: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    ended: bool,
    billed_through: Option<NaiveDate>,
    /// It was changed in Harbor, so a file brings no more than its last billed day, as long as Harbor has billed no day of its plan.
    changed_here: bool,
    plan_billed: bool,
    /// The last day that Harbor billed itself and may still correct.
    settles_to: Option<NaiveDate>,
    later: Value,
    /// What others pay of it.
    shared: Value,
    /// Its freezes that came from the files and were not changed here since.
    frozen: Value,
    new_club: Option<String>,
    new_payer: Option<String>,
    new_plan: Option<String>,
    new_cadence: Option<String>,
    new_plan_kept: bool,
}

const CADENCE: &str = "This changes how often memberships would be charged. Say on the import that it should. Until then the plan stays as it is.";
const OVER: &str = "This freeze is over and no longer in the files. It stays in Harbor, so those days are not charged.";
const FOLLOWS: &str = "This changes a membership. Harbor does not charge it yet, so it follows the files.";
const CHANGE: &str = "This changes what Harbor charges for a membership. Say on the import that it should. Until then it stays as it is.";

const OVER_BY_THEN: &str = "This price ends before the first day that Harbor has not billed. What was billed stays as it is. For the difference, give a credit or add a charge in Harbor.";
const IN_HARBOR: &str = "No file can change this any more. Make the change in Harbor.";

/// What the reason is said under, so that what only needs a yes stands apart from what has to be done in Harbor.
pub(super) fn kind(d: &Arrival) -> &'static str {
    if d.cannot.is_some() { IN_HARBOR } else { CHANGE }
}

/// The club, the payer and the plan of a row, where they are in Harbor.
type Places = (Option<Uuid>, Option<Uuid>, Option<Uuid>);

/// Which of the differences the rows of a file bring.
fn brought_by(file: &str, what: &str) -> bool {
    match file {
        "plans" => what == "cadence",
        "price_changes" | "membership_people" => what == "later_prices",
        "freezes" => ["later_prices", "freezes"].contains(&what),
        "membership_payers" => what == "shared",
        _ => !["later_prices", "freezes", "shared"].contains(&what),
    }
}

fn day(d: Option<NaiveDate>) -> String {
    d.map_or("none".into(), |d| d.to_string())
}

impl Listed {
    /// What rows of memberships say that Harbor does not follow, because they were changed in Harbor: why a last billed day can't be, and
    /// all else that differs. Where the last billed day of a row is dealt with already, nothing is said of it here.
    pub(super) async fn beside(
        &self,
        db: &mut PgConnection,
        source: &str,
        batch: Option<Uuid>,
        links: &Links,
        rows: &[(&Row, Uuid, bool)],
    ) -> Result<(HashMap<String, Refusal>, HashMap<String, Vec<ArrivalChange>>)> {
        const FILE: &str = "memberships";
        let own: Vec<(&str, Option<Uuid>)> = rows.iter().map(|(r, id, _)| (r.id.as_str(), Some(*id))).collect();
        let mut found = self.look(db, source, batch, links, &own).await?;
        rows.iter().filter(|r| r.2).for_each(|(r, ..)| {
            found.refused.remove(&r.id);
        });
        let there: Vec<(String, Uuid)> = rows.iter().filter(|(r, ..)| !found.refused.contains_key(&r.id)).map(|(r, id, _)| (r.id.clone(), *id)).collect();
        let mut others = HashMap::new();
        for (mut d, charged) in self.differ(db, source, batch, links, &there, &found.billed, FILE, true).await? {
            d.differs.retain(|c| c.what != "billed_through");
            if charged && d.differs.iter().any(|c| brought_by(FILE, &c.what)) {
                others.insert(d.number, d.differs);
            }
        }
        Ok((found.refused, others))
    }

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
                for (d, charged) in self.differ(db, source, batch, links, &there, &found.billed, file, false).await? {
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
                let mut billed: HashMap<&str, usize> = HashMap::new();
                let mut follow: HashMap<&str, usize> = HashMap::new();
                for (d, charged) in self.differ(db, source, batch, links, &there, &HashMap::new(), file, false).await? {
                    if !charged && let Some(row) = plan_of.get(d.number.as_str()) {
                        *follow.entry(row).or_default() += 1;
                    }
                    if charged
                        && !self.agreed_to(&d)
                        && let Some(row) = plan_of.get(d.number.as_str())
                    {
                        *waits.entry(row).or_default() += 1;
                        if d.cannot.is_some() {
                            *billed.entry(row).or_default() += 1;
                        }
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
                    let (then, kind) = match billed.get(row) {
                        Some(n) => (format!("Harbor billed {n} of them, so the plan stays as it is. Give these members another plan in Harbor."), IN_HARBOR),
                        None => ("Say on this import that it should. Until then the plan stays as it is.".into(), CADENCE),
                    };
                    let message = format!("This changes how often {who} would be charged. {then}");
                    found.refused.insert(row.into(), Refusal { column: "billing_cadence", message, kind });
                }
                Ok(found)
            }
            "price_changes" | "membership_people" | "freezes" => {
                let mut found = Found::default();
                let mut by: HashMap<String, Vec<&str>> = HashMap::new();
                let mut there: HashMap<String, Uuid> = HashMap::new();
                let of = |row: &Row| {
                    let number = row.text("membership_id").map(|m| self.stands_for(m).unwrap_or(m))?;
                    Some((number.to_string(), links.find("memberships", number)?))
                };
                let billed = match file {
                    "price_changes" => prices::billed_to(db, &rows.iter().filter_map(|(r, _)| Some(of(r)?.1)).collect::<Vec<_>>()).await?,
                    _ => HashMap::new(),
                };
                for (row, _) in rows {
                    let Some((number, id)) = of(row) else { continue };
                    let ends = row.text("ends_on").and_then(|d| d.parse::<NaiveDate>().ok());
                    if let Some((last, to)) = billed.get(&id).zip(ends).filter(|(last, to)| to <= last) {
                        let message = format!(
                            "Harbor billed this membership up to {last}, and this price ends on {to}. What was billed stays as it is. For the difference, give a credit or add a charge in Harbor."
                        );
                        found.refused.insert(row.id.clone(), Refusal { column: "ends_on", message, kind: OVER_BY_THEN });
                        continue;
                    }
                    by.entry(number.clone()).or_default().push(&row.id);
                    there.insert(number, id);
                }
                for (d, charged) in self.differ(db, source, batch, links, &there.into_iter().collect::<Vec<_>>(), &HashMap::new(), file, false).await? {
                    if !charged && file != "price_changes" {
                        continue;
                    }
                    self.say(&mut found, &d, charged, by.get(&d.number).map(Vec::as_slice).unwrap_or_default());
                }
                Ok(found)
            }
            _ => Ok(Found::default()),
        }
    }

    /// Memberships that others share after these files, and that wait for a person because Harbor charges them. All of them are asked
    /// about at once, since a part that is gone has no row.
    pub async fn shares_that_wait(&self, db: &mut PgConnection, source: &str, batch: Option<Uuid>, links: &Links) -> Result<Vec<Arrival>> {
        let Some(here) = links.0.get("memberships").filter(|_| !self.shared_anew.is_empty()) else { return Ok(Vec::new()) };
        let there: Vec<(String, Uuid)> = here.iter().filter(|(_, id)| self.shared_anew.contains(id)).map(|(number, id)| (number.clone(), *id)).collect();
        let all = self.differ(db, source, batch, links, &there, &HashMap::new(), "membership_payers", false).await?;
        Ok(all.into_iter().filter(|(d, charged)| *charged && !self.agreed_to(d)).map(|(d, _)| self.asked(d)).collect())
    }

    /// Prices for a time and freezes that a complete export no longer has. Those that Harbor goes by stay until a person says otherwise.
    pub async fn look_at_gone(
        &self,
        db: &mut PgConnection,
        checked: &Checked,
        batch: Option<Uuid>,
        links: &Links,
        file: &str,
    ) -> Result<(BTreeSet<String>, Found)> {
        let mut found = Found::default();
        let mut stay = BTreeSet::new();
        let freezes = file == "freezes";
        if !self.whole || if freezes { self.freezes.is_empty() } else { self.later.is_empty() } {
            return Ok((stay, found));
        }
        let kept: Vec<&str> = if freezes {
            self.freezes.values().flat_map(HashMap::keys).chain(&self.unread_freezes).map(String::as_str).collect()
        } else {
            self.later.values().flatten().map(|l| &l.0).chain(&self.unread).map(String::as_str).collect()
        };
        if freezes {
            found.told = over(db, &checked.source, &kept).await?;
        }
        let sql = format!(
            "SELECT r.source_key, coalesce(x.source_key, b.membership_id::text), b.membership_id FROM platform.import_record r JOIN {} b ON b.id = r.target_id
             LEFT JOIN platform.import_record x ON x.source = r.source AND x.file = 'memberships' AND x.target_id = b.membership_id
             WHERE r.source = $1 AND r.file = $3 AND r.gone_at IS NULL AND r.source_key <> ALL($2){}",
            super::table(file),
            if freezes { THEIRS } else { "" }
        );
        let gone: Vec<(String, String, Uuid)> = sqlx::query_as(fixed(sql)).bind(&checked.source).bind(kept).bind(file).fetch_all(&mut *db).await?;
        let there: HashMap<String, Uuid> = gone.iter().map(|(_, number, id)| (number.clone(), *id)).collect();
        for (d, charged) in self.differ(db, &checked.source, batch, links, &there.into_iter().collect::<Vec<_>>(), &HashMap::new(), file, false).await? {
            if freezes && !charged {
                continue;
            }
            let rows: Vec<&str> = gone.iter().filter(|g| g.1 == d.number).map(|g| g.0.as_str()).filter(|key| !found.told.contains_key(*key)).collect();
            if rows.is_empty() {
                continue;
            }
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
        let message = why(&d);
        found.refused.extend(rows.iter().map(|r| (r.to_string(), Refusal { column: column(&d), message: message.clone(), kind: kind(&d) })));
        found.waiting.push(d);
    }

    /// A person said yes to exactly this. What was written of it since no longer differs. The last billed day counts only where the yes
    /// is about it.
    fn agreed_to(&self, d: &Arrival) -> bool {
        if d.cannot.is_some() || d.billed_first_to.is_some() {
            return false;
        }
        // A load that was cut off has taken the old parts away and written some of the new ones, so only what comes is compared.
        let same = |was: &ArrivalChange, c: &ArrivalChange| was == c || c.what == "shared" && (&was.what, &was.now) == (&c.what, &c.now);
        // Days that the files call paid are a question of their own, so another one of them changes no answer about the rest.
        let days = d.differs.iter().any(|c| c.what == "billed_through");
        let shown = |was: &Arrival| {
            d.since(was).iter().all(|c| !days && c.what == "billed_through") && d.differs.iter().all(|c| was.differs.iter().any(|w| same(w, c)))
        };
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

    /// The memberships that would be different after these files, as they would be, and whether Harbor charges them. One that was changed
    /// in Harbor takes only its last billed day from them. With `also_changed_here` all that the files say of it is compared.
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
        also_changed_here: bool,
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
        let mut all: Vec<Stands> = sqlx::query_as(
            "SELECT r.number, m.id, m.club_id, c.name AS club, platform.today(m.club_id) AS today, a.person_id AS payer_id, p.id AS plan_id, p.name AS plan, p.billing_cadence AS cadence,
               platform.billed_by_harbor(m.club_id, a.person_id) OR r.club_id IS NOT NULL AND platform.billed_by_harbor(r.club_id, r.payer) AS charged,
               platform.billed_by_harbor(m.club_id, a.person_id) AND platform.harbor_began(m.club_id, a.person_id) AS asks,
               billing.at_old_prices_to(m.id) AS billed_first_to,
               (SELECT first_name || ' ' || last_name FROM people.person WHERE id = a.person_id) AS payer,
               (SELECT min(source_key) FROM platform.import_record WHERE source = $3 AND file = 'people' AND target_id = a.person_id) AS payer_number,
               (SELECT string_agg(h.first_name || ' ' || h.last_name, ', ' ORDER BY h.id) FROM memberships.membership_person o JOIN people.person h ON h.id = o.person_id
                 WHERE o.membership_id = m.id AND (o.ends_on IS NULL OR o.ends_on >= platform.today(m.club_id))) AS people,
               (SELECT o.person_id FROM memberships.membership_person o WHERE o.membership_id = m.id ORDER BY o.ends_on IS NULL OR o.ends_on >= platform.today(m.club_id) DESC, o.id LIMIT 1) AS member_id,
               coalesce((SELECT amount_minor FROM memberships.membership_price_line WHERE membership_id = m.id AND NOT for_a_while
                 ORDER BY reason = 'imported' AND NOT EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id) DESC,
                   starts_on <= platform.today(m.club_id) DESC, starts_on DESC LIMIT 1), 0) AS amount,
               a.currency::text AS currency, m.starts_on, m.ends_on, m.state = 'ended' AS ended, m.billed_through,
               EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id) AS changed_here,
               EXISTS (SELECT 1 FROM billing.days_to_settle WHERE membership_id = m.id AND addon_id IS NULL) AS plan_billed,
               (SELECT max(last_day) FROM billing.days_to_settle WHERE membership_id = m.id) AS settles_to,
               coalesce((SELECT jsonb_agg(jsonb_build_object('key', x.source_key, 'starts_on', b.starts_on, 'ends_on', b.ends_on, 'amount_minor', b.amount_minor))
                 FROM memberships.brought_price b LEFT JOIN platform.import_record x ON x.source = $3 AND x.file = 'price_changes' AND x.target_id = b.id WHERE b.membership_id = m.id), '[]') AS later,
               coalesce((SELECT jsonb_agg(jsonb_build_object('name', s.name, 'number', coalesce((SELECT min(x.source_key) FROM platform.import_record x WHERE x.source = $3 AND x.file = s.file AND x.target_id = s.who), ''),
                   'agreed', s.agreed, 'amount_minor', s.amount_minor, 'currency', CASE WHEN s.amount_minor IS NOT NULL THEN a.currency END, 'ppm', s.ppm,
                   'starts_on', nullif(s.starts_on, m.starts_on), 'ends_on', s.ends_on) ORDER BY s.made_at NULLS FIRST, s.id)
                 FROM (SELECT coalesce(h.first_name || ' ' || h.last_name, o.name) AS name, s.amount_minor, CASE WHEN NOT s.rest THEN s.share_ppm END AS ppm, s.starts_on, s.ends_on, s.created_at AS made_at, s.id,
                       false AS agreed, coalesce(h.id, o.id) AS who, CASE WHEN h.id IS NULL THEN 'companies' ELSE 'people' END AS file
                     FROM billing.split s JOIN billing.account y ON y.id = s.account_id LEFT JOIN people.person h ON h.id = y.person_id LEFT JOIN people.company o ON o.id = y.company_id WHERE s.membership_id = m.id
                   UNION ALL SELECT o.name, NULL, s.basis_points * 100, s.starts_on, s.ends_on, NULL, s.id, true, o.id, 'companies' FROM memberships.membership_share s JOIN people.company o ON o.id = s.company_id WHERE s.membership_id = m.id) s), '[]') AS shared,
               coalesce((SELECT jsonb_agg(jsonb_build_object('key', x.source_key, 'starts_on', f.starts_on, 'ends_on', f.ends_on) ORDER BY f.starts_on, f.id)
                 FROM memberships.membership_freeze f JOIN platform.import_record x ON x.source = $3 AND x.file = 'freezes' AND x.target_id = f.id AND x.target_version = f.version
                 WHERE f.membership_id = m.id AND NOT EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id)), '[]') AS frozen,
               (SELECT name FROM platform.club WHERE id = r.club_id) AS new_club, (SELECT first_name || ' ' || last_name FROM people.person WHERE id = r.payer) AS new_payer,
               n.name AS new_plan, n.billing_cadence AS new_cadence,
               -- A plan that was changed in Harbor stays as it is there. Any other one becomes what the files say.
               coalesce((SELECT i.target_version IS DISTINCT FROM n.version FROM platform.import_record i WHERE i.source = $3 AND i.file = 'plans' AND i.target_id = n.id LIMIT 1), true) AS new_plan_kept
             FROM jsonb_to_recordset($1) r(number text, id uuid, club_id uuid, payer uuid, plan_id uuid) JOIN memberships.membership m ON m.id = r.id JOIN platform.club c ON c.id = m.club_id
             JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan p ON p.id = m.plan_id LEFT JOIN catalog.plan n ON n.id =
               CASE WHEN r.plan_id IS NULL OR NOT $4 AND EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id) THEN m.plan_id ELSE r.plan_id END
             -- One that came with this same import was looked at as a new one.
             WHERE NOT EXISTS (SELECT 1 FROM platform.import_record i JOIN platform.import_batch b ON b.id = i.batch_id
               WHERE i.target_id = m.id AND i.file = 'memberships' AND b.id = $2 AND m.version = 1 AND m.created_at >= b.created_at) ORDER BY r.number",
        )
        .bind(json!(told))
        .bind(batch)
        .bind(source)
        .bind(also_changed_here)
        .fetch_all(&mut *db)
        .await?;
        if also_changed_here {
            all.iter_mut().for_each(|s| s.changed_here = false);
        }
        let no_day: Vec<Uuid> = all.iter().filter(|s| s.asks && s.billed_through.is_none()).map(|s| s.id).collect();
        if !no_day.is_empty() {
            let nobody = crate::billing::owed::nobody_said(db, &no_day).await?;
            all.iter_mut().for_each(|s| s.nobody_said = nobody.contains(&s.id));
        }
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

    /// The freezes that lose days with these files, as they are and as they would be, and the first of those days. Harbor charges for them then. One that is
    /// new or goes on longer only makes it charge less. One that is over stays when the files no longer have it.
    fn shorter(&self, number: &str, here: &Value, today: NaiveDate) -> Result<(String, String, Option<NaiveDate>)> {
        let (mut before, mut now, mut first) = (Vec::new(), Vec::new(), Vec::new());
        let words = |from: NaiveDate, to: Option<NaiveDate>| format!("{from} to {}", to.map_or("open".into(), |d| d.to_string()));
        for f in here.as_array().into_iter().flatten() {
            let Some(key) = f["key"].as_str() else { continue };
            let (was_from, was_to): (NaiveDate, Option<NaiveDate>) = serde_json::from_value(json!([f["starts_on"], f["ends_on"]]))?;
            let Some(&(from, to)) = self.freezes.get(number).and_then(|f| f.get(key)) else {
                let gone = self.whole && !self.freezes.is_empty() && !self.unread_freezes.contains(key) && !self.freezes.values().any(|f| f.contains_key(key));
                if gone && was_to.is_none_or(|to| to >= today) {
                    before.push(words(was_from, was_to));
                    now.push("none".into());
                    first.push(was_from);
                }
                continue;
            };
            if from > was_from || to.is_some_and(|to| was_to.is_none_or(|was| to < was)) {
                before.push(words(was_from, was_to));
                now.push(words(from, to));
                first.push(if from > was_from { was_from } else { to.and_then(|to| to.succ_opt()).unwrap_or(was_from) });
            }
        }
        Ok((before.join(", "), now.join(", "), first.into_iter().min()))
    }

    fn as_it_would_be(&self, s: &Stands, to: Option<Places>, billed: Option<NaiveDate>, plans: &HashMap<Uuid, &String>) -> Result<Arrival> {
        let sent = self.rows.get(&s.number);
        let (b, to) = if s.changed_here { (None, None) } else { (sent, to) };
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
        let mut later: Vec<LaterPrice> =
            if s.changed_here { was.clone() } else { self.later.get(&s.number).into_iter().flatten().map(|l| l.1.clone()).chain(stay).collect() };
        let first = s.settles_to.and_then(|d| d.succ_opt());
        let dates: HashMap<LaterPrice, NaiveDate> =
            later.iter().filter_map(|l| Some((LaterPrice { starts_on: first.filter(|f| *f > l.starts_on)?, ..l.clone() }, l.starts_on))).collect();
        for list in [&mut was, &mut later] {
            list.retain(|l| current(l));
            not_billed(list, first);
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
                    billed_through: sent.filter(|_| s.changed_here && !s.plan_billed).and_then(|b| billed.or(b.billed)).max(s.billed_through),
                    payer: payer.clone(),
                    shared: self.shared.get(&s.number).cloned().unwrap_or_default(),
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
        d.member_id = s.member_id;
        d.later_prices = later;
        d.was = Some(ArrivalPrice { amount_minor: s.amount, currency: s.currency.clone(), cadence: s.cadence.clone() });

        let later = |list: &[LaterPrice], currency: &str| match list {
            [] => "none".to_string(),
            all => all
                .iter()
                .map(|p| {
                    let theirs = dates.get(p).filter(|_| !was.contains(p)).map(|d| format!(" ({d} in the files)")).unwrap_or_default();
                    format!("{} from {}{theirs}{}", amount(p.amount_minor, currency), p.starts_on, p.ends_on.map(|e| format!(" to {e}")).unwrap_or_default())
                })
                .collect::<Vec<_>>()
                .join(", "),
        };
        let moved = |to: Option<Option<Uuid>>, from: Option<Uuid>| to.is_some_and(|to| to != from);
        let ended = b.map_or(s.ended, |b| b.ended);
        let sharing = s.shared.as_array().into_iter().flatten().map(|p| {
            let mut part: PaidPart = serde_json::from_value(p.clone())?;
            part.percent = p["ppm"].as_i64().map(percent);
            Ok(part)
        });
        let sharing = sharing.collect::<Result<Vec<_>>>()?;
        // What a yes leaves as it is in Harbor is never shown as part of it.
        let theirs = std::mem::take(&mut d.shared);
        let kept = self.shared_kept.contains(&s.id) || !self.shared_anew.contains(&s.id) && theirs.is_empty();
        d.shared = if kept { sharing.clone() } else { theirs.clone() };
        if self.shared_kept.contains(&s.id) && shared_in_words(&sharing) != shared_in_words(&theirs) {
            d.stays = vec![ArrivalChange { what: "shared".into(), before: shared_in_words(&sharing), now: shared_in_words(&theirs) }];
        }
        let next = s.billed_through.max(d.billed_through).max(s.settles_to).and_then(|b| b.succ_opt()).unwrap_or(d.starts_on).max(d.starts_on);
        let before = (s.payer_number.as_deref().unwrap_or_default(), payer.as_str());
        d.pays = each(&d, before, (b.map_or(before.0, |b| &b.payer), &d.payer), &sharing, next);
        let other = d.shared.iter().filter(|p| p.ends_on.is_none_or(|e| e >= s.today)).find_map(|p| p.currency.as_ref().filter(|c| **c != d.currency));
        d.cannot = other.filter(|_| kept).map(|c| {
            format!("Someone pays a fixed amount in {c} for this membership, and the files have it in {}. End their part in Harbor first, and add it again after the change.", d.currency)
        });
        let (frozen, freezes, charged_from) = self.shorter(&s.number, &s.frozen, s.today)?;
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
            ("shared", self.shared_anew.contains(&s.id), shared_in_words(&sharing), shared_in_words(&d.shared)),
            ("freezes", !freezes.is_empty(), frozen, freezes),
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
        // A yes to another price is no answer about days that the files call paid. Where nobody knows a last billed day, Harbor bills
        // nothing, and the day of the files is the first one there is.
        let days = |c: &ArrivalChange| c.what == "billed_through";
        if s.asks && !s.nobody_said && d.billed_through > s.billed_through && d.differs.iter().any(days) && !d.differs.iter().all(days) {
            d.also_paid = d.differs.extract_if(.., |c| days(c)).next();
            d.billed_here = s.billed_through;
        }
        if s.asks && !d.differs.iter().all(days) {
            d.billed_first_to = s.billed_first_to;
        }
        let Some(last) = s.settles_to else { return Ok(d) };
        let differs = |what: &[&str]| d.differs.iter().any(|c| what.contains(&c.what.as_str()));
        let moved = d.later_prices.iter().any(|p| dates.contains_key(p) && !was.contains(p));
        let (price, freeze) = (differs(&["price"]) || moved, differs(&["freezes"]));
        // A file says each of these once, for all days, and the days that were billed stay as they were billed.
        let for_all_days = differs(&["cadence", "plan", "payer", "club", "starts_on"]);
        if s.currency != d.currency {
            d.cannot = Some(format!("Harbor billed this membership in {} up to {last}. End it in Harbor and add a new one in {}.", s.currency, d.currency));
        } else if for_all_days {
            d.cannot = Some(format!("Harbor billed this membership up to {last}. Make this change in Harbor."));
        }
        if d.cannot.is_none() {
            d.price_from = first.max(d.billed_first_to.and_then(|to| to.succ_opt())).filter(|_| price);
            d.corrects_to = charged_from.filter(|from| freeze && *from <= last).map(|_| last);
        }
        Ok(d)
    }
}

/// Leaves only what these prices say from this day on, the first that Harbor has not billed.
fn not_billed(prices: &mut Vec<LaterPrice>, first: Option<NaiveDate>) {
    let Some(first) = first else { return };
    let usual = prices.iter().filter(|p| p.ends_on.is_none() && p.starts_on <= first).map(|p| p.starts_on).max();
    prices.retain(|p| match p.ends_on {
        Some(to) => to >= first,
        None => usual.is_none_or(|u| p.starts_on >= u),
    });
    prices.iter_mut().for_each(|p| p.starts_on = p.starts_on.max(first));
}

/// What everybody pays of the usual price on this day, as Harbor has it and after the change.
fn each(d: &Arrival, payer: (&str, &str), new_payer: (&str, &str), sharing: &[PaidPart], day: NaiveDate) -> Vec<ArrivalPayer> {
    if sharing.is_empty() && d.shared.is_empty() {
        return Vec::new();
    }
    let parts = |all: &[PaidPart]| -> Vec<Part<(String, String)>> {
        let pays = |p: &PaidPart| match (p.amount_minor, p.percent.as_deref().map(ppm)) {
            (Some(minor), _) => Pays::Amount(minor),
            (_, Some(ppm)) if p.agreed => Pays::Agreement(ppm),
            (_, Some(ppm)) => Pays::Share(ppm),
            _ => Pays::Rest,
        };
        all.iter().map(|p| Part { who: (p.number.clone(), p.name.clone()), pays: pays(p), from: p.starts_on, to: p.ends_on }).collect()
    };
    let (before, now) = (parts(sharing), parts(&d.shared));
    let mut out: Vec<ArrivalPayer> = Vec::new();
    let mut add = |(number, name): (&str, &str), before_minor: i64, now_minor: i64| {
        let same = |p: &&mut ArrivalPayer| if number.is_empty() { p.number.is_empty() && p.name == name } else { p.number == number };
        match out.iter_mut().find(same) {
            Some(p) => {
                p.before_minor += before_minor;
                p.now_minor += now_minor;
            }
            None => out.push(ArrivalPayer { name: name.into(), number: number.into(), before_minor, now_minor }),
        }
    };
    let index = |parts: &[Part<(String, String)>]| -> Vec<Part<usize>> {
        parts.iter().enumerate().map(|(who, p)| Part { who, pays: p.pays, from: p.from, to: p.to }).collect()
    };
    for (who, minor) in share(d.amount_minor, usize::MAX, &index(&now), day) {
        add(now.get(who).map_or(new_payer, |p| (p.who.0.as_str(), p.who.1.as_str())), 0, minor);
    }
    for (who, minor) in share(d.was.as_ref().map_or(0, |w| w.amount_minor), usize::MAX, &index(&before), day) {
        add(before.get(who).map_or(payer, |p| (p.who.0.as_str(), p.who.1.as_str())), minor, 0);
    }
    out.retain(|p| (p.before_minor, p.now_minor) != (0, 0));
    out
}

/// What the other system still runs of a brought freeze.
const THEIRS: &str = " AND NOT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = b.membership_id)
  AND (SELECT platform.runner(m.club_id, 'memberships', a.person_id) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = b.membership_id) IS DISTINCT FROM 'here'";

/// Freezes that are over and no longer in the files. Where Harbor charges they stay, and that is said once.
async fn over(db: &mut PgConnection, source: &str, kept: &[&str]) -> Result<HashMap<String, (String, Option<&'static str>)>> {
    let sql = format!(
        "SELECT r.source_key, coalesce(p.first_name || ' ' || p.last_name, c.name, 'a member'), b.starts_on, b.ends_on
         FROM platform.import_record r JOIN memberships.membership_freeze b ON b.id = r.target_id JOIN memberships.membership m ON m.id = b.membership_id
         JOIN billing.account a ON a.id = m.account_id LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id
         WHERE r.source = $1 AND r.file = 'freezes' AND r.gone_at IS NULL AND r.source_key <> ALL($2) AND b.ends_on < platform.today(m.club_id)
           AND platform.billed_by_harbor(m.club_id, a.person_id){THEIRS}"
    );
    let all: Vec<(String, String, NaiveDate, NaiveDate)> = sqlx::query_as(fixed(sql)).bind(source).bind(kept).fetch_all(db).await?;
    let told = |who: String, from, to| {
        format!("The freeze of {who} from {from} to {to} is over and no longer in your files. It stays in Harbor, so those days are not charged.")
    };
    Ok(all.into_iter().map(|(key, who, from, to)| (key, (told(who, from, to), Some(OVER)))).collect())
}

/// Why a change of a membership waits.
pub(super) fn why(d: &Arrival) -> String {
    let first = match (&d.cannot, d.billed_first_to) {
        (Some(reason), _) => reason.clone(),
        (_, Some(day)) => {
            format!(
                "Somebody said that the days up to {day} are billed at the price Harbor has now. Send the files again once they are billed, and say yes to it then."
            )
        }
        _ => "Say on this import that it should.".into(),
    };
    let mut message = format!("This changes what Harbor charges for {}: {}. {first} Until then it stays as it is.", d.person, in_words(&d.differs));
    if let Some(from) = d.price_from {
        message += &format!(" The new price holds from {from}. What Harbor billed before stays as it is.");
    }
    if let Some(day) = d.corrects_to {
        message += &format!(" Harbor billed up to {day}. The days that are no longer frozen are worked out on the next bill.");
    }
    for c in &d.stays {
        message += &format!(" Who pays a part stays as it is in Harbor, {}. The files have {}. Make that change in Harbor.", c.before, c.now);
    }
    if let Some(days) = &d.also_paid {
        message += &format!(" The files also call it paid up to {}. That is asked on its own.", days.now);
    }
    if d.changed.is_empty() {
        return message;
    }
    format!("Somebody answered for this before it changed: {}. {message}", in_words(&d.changed))
}

/// The column the reason belongs to.
fn column(d: &Arrival) -> &'static str {
    match d.differs.first().map(|c| c.what.as_str()) {
        Some("price" | "later_prices") => "amount",
        Some("plan" | "cadence") => "plan_id",
        Some("payer") => "payer_person_id",
        Some("shared" | "freezes") => "membership_id",
        Some("club") => "club_id",
        Some("starts_on") => "starts_on",
        Some("ends_on") => "ends_on",
        _ => "billed_through",
    }
}
