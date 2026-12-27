//! The list of clubs, with how each of them stands.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::error::{Problem, Result};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};
use crate::moving_payments::nobody::{billed_by, billed_monthly};

/// The clubs with the day it is there.
macro_rules! days {
    () => {
        "(SELECT id, platform.today(id) AS today FROM platform.club OFFSET 0) t"
    };
}

/// What should have been paid by now and is not, at each club. It is what `billing.overdue` says of each payer: what people owe is
/// kept by the day it had to be paid, and what companies owe is worked out here for all of them at once. So is all of it at a club
/// whose days are not written yet.
macro_rules! late {
    ($of:literal) => {
        concat!(
            "(SELECT z.club_id, sum(z.minor)::bigint AS minor FROM (
              SELECT w.club_id, sum(w.minor) AS minor FROM ",
            days!(),
            " JOIN billing.falls_due_kept k ON k.club_id = t.id JOIN billing.falls_due w ON w.club_id = t.id AND w.due_on < t.today WHERE true",
            $of,
            " GROUP BY w.club_id
              UNION ALL
              SELECT w.club_id, sum(greatest(0, least(w.open_minor, w.open_minor - coalesce(s.open, 0) + coalesce(s.late, 0) - coalesce(l.later, 0))
                - CASE WHEN w.open_minor > coalesce(s.open, 0) + coalesce(l.dated, 0)
                    AND EXISTS (SELECT 1 FROM billing.ledger_entry e WHERE e.account_id = w.account_id AND e.entry_date >= t.today AND e.ledger_code = 'receivable' AND e.amount_minor > 0)
                    THEN billing.put_on_since(w.account_id, (w.open_minor - coalesce(s.open, 0) - coalesce(l.dated, 0))::bigint, t.today) ELSE 0 END)) AS minor
              FROM ",
            days!(),
            " JOIN billing.owing w ON w.club_id = t.id
              CROSS JOIN LATERAL (SELECT sum(s.open_minor) AS open, sum(CASE WHEN p.id IS NULL THEN CASE WHEN s.due_on < t.today THEN s.open_minor ELSE 0 END
                  ELSE greatest(0, coalesce((SELECT sum(i.amount_minor) FROM billing.installment i WHERE i.plan_id = p.id AND i.due_on < t.today), 0) - (p.total_minor - s.open_minor)) END) AS late
                FROM billing.invoice_standing s LEFT JOIN billing.installment_plan p ON p.invoice_id = s.id WHERE s.account_id = w.account_id AND s.open_minor > 0) s
              CROSS JOIN LATERAL (SELECT sum(o.open_minor) FILTER (WHERE o.due_on >= t.today) AS later, sum(o.open_minor) FILTER (WHERE o.due_on IS NOT NULL) AS dated
                FROM billing.old_invoice o WHERE o.account_id = w.account_id AND o.open_minor > 0) l
              WHERE w.open_minor > 0 AND (w.person_id IS NULL OR NOT EXISTS (SELECT 1 FROM billing.falls_due_kept k WHERE k.club_id = w.club_id))",
            $of,
            " GROUP BY w.club_id) z GROUP BY z.club_id)"
        )
    };
}

/// Clubs whose members Harbor does not bill. Money that is still open there from before is not hidden by it.
const NOT_BILLED: &str = "h.billed_by IN ('other_system', 'nobody_said')";

const CLUBS: List = List {
    name: "clubs",
    from: concat!("platform.club r JOIN ", billed_by!(), " h ON h.club_id = r.id"),
    mine: "r.id = ANY({})",
    at: "r.id = ANY({})",
    many: None,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("country", Holds::Text).sort(&["r.country::text"]),
        Field::new("state", Holds::OneOf(&["planned", "open", "closed"])).is("r.state = ANY({})"),
        Field::new("active", Holds::Number)
            .join("LEFT JOIN (SELECT club_id, count(*) AS n FROM memberships.membership WHERE state = 'active' AND ({at}::uuid[] IS NULL OR club_id = ANY({at})) GROUP BY club_id) a ON a.club_id = r.id")
            .is("coalesce(a.n, 0)")
            .sort(&["coalesce(a.n, 0)"]),
        Field::new("frozen", Holds::Number)
            .join("LEFT JOIN (SELECT club_id, count(*) AS n FROM memberships.membership WHERE state = 'frozen' AND ({at}::uuid[] IS NULL OR club_id = ANY({at})) GROUP BY club_id) f ON f.club_id = r.id")
            .is("coalesce(f.n, 0)")
            .sort(&["coalesce(f.n, 0)"]),
        Field::new("owing", Holds::Number)
            .join("LEFT JOIN (SELECT club_id, count(DISTINCT person_id) AS n FROM billing.owing WHERE open_minor > 0 AND ({at}::uuid[] IS NULL OR club_id = ANY({at})) GROUP BY club_id) o ON o.club_id = r.id")
            .is("coalesce(o.n, 0)")
            .last("coalesce(o.n, 0) = 0 AND h.billed_by IN ('other_system', 'nobody_said')")
            .sort(&["coalesce(o.n, 0)"]),
        Field::new("overdue", Holds::Number)
            .join(concat!("LEFT JOIN ", late!(" AND ({at}::uuid[] IS NULL OR w.club_id = ANY({at}))"), " d ON d.club_id = r.id"))
            .of("r.currency")
            .last("coalesce(d.minor, 0) = 0 AND h.billed_by IN ('other_system', 'nobody_said')")
            .sort(&["coalesce(d.minor, 0)"]),
        Field::new("monthly", Holds::Number)
            .join(concat!("LEFT JOIN ", billed_monthly!("{today}"), " b ON b.club_id = r.id AND b.currency = r.currency"))
            .of("r.currency")
            .last(NOT_BILLED)
            .sort(&["coalesce(b.month_minor, 0)"]),
        Field::new("no_way_to_pay", Holds::Number)
            .join("LEFT JOIN (SELECT home_club_id, count(*) AS n FROM people.listed WHERE lacks_way AND ({at}::uuid[] IS NULL OR home_club_id = ANY({at})) GROUP BY home_club_id) w ON w.home_club_id = r.id")
            .is("coalesce(w.n, 0)")
            .sort(&["coalesce(w.n, 0)"]),
    ],
    usual: "name",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct ClubRow {
    pub id: Uuid,
    pub name: String,
    /// `planned`, `open` or `closed`.
    pub state: String,
    pub country: String,
    pub currency: String,
    pub time_zone: String,
    /// Memberships. Null for whoever does not see the members of the club.
    pub active: Option<i64>,
    pub frozen: Option<i64>,
    /// `harbor`, `some_members` where Harbor bills some of them and the other system the rest, `other_system` while a move is
    /// planned, or `nobody_said`. With the last two, what is billed each month is null, and so is what is owed unless something is
    /// still open in Harbor. Null, as the four after it, for whoever does not see the billing of the club.
    pub billed_by: Option<String>,
    /// People who owe the club something.
    pub owing: Option<i64>,
    /// What should have been paid by now and is not, by people and companies.
    pub overdue_minor: Option<i64>,
    /// Its members who have chosen no way to pay, and need one.
    pub no_way_to_pay: Option<i64>,
    /// What active memberships are billed each month. A yearly price counts for a twelfth.
    pub monthly_minor: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct ClubPage {
    pub rows: Vec<ClubRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A question about numbers is only answered for the clubs whose numbers the caller sees.
fn answers_for(caller: &Caller, ask: &Ask) -> Result<Option<Vec<Uuid>>> {
    let mut mine = caller.any_clubs();
    for (fields, right) in [(&["active", "frozen"][..], "people.read"), (&["owing", "overdue", "monthly", "no_way_to_pay"][..], "billing.read")] {
        if ask.uses(fields) {
            mine = overlap(mine, caller.clubs(right)?);
        }
    }
    Ok(mine)
}

/// A page of the clubs.
#[utoipa::path(get, path = "/v1/clubs/page", operation_id = "pageClubs", tag = "Clubs", params(Ask),
    responses((status = 200, body = ClubPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ClubPage>> {
    let asked = CLUBS.read(&mut *app.pool.acquire().await?, &ask, answers_for(&caller, &ask)?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = sqlx::query_as(
        concat!("SELECT r.id, r.name, r.state, r.country::text AS country, r.currency::text AS currency, r.time_zone,
           CASE WHEN x.members THEN coalesce(m.active, 0) END AS active, CASE WHEN x.members THEN coalesce(m.frozen, 0) END AS frozen,
           CASE WHEN x.bills THEN x.billed_by END AS billed_by,
           CASE WHEN x.here THEN coalesce(o.n, 0) WHEN x.bills THEN nullif(o.n, 0) END AS owing, CASE WHEN x.here THEN coalesce(d.minor, 0) WHEN x.bills THEN nullif(d.minor, 0) END AS overdue_minor, CASE WHEN x.bills THEN coalesce(w.n, 0) END AS no_way_to_pay,
           CASE WHEN x.here THEN coalesce(b.month_minor, 0) END AS monthly_minor
         FROM (SELECT u.id, u.n, $2::uuid[] IS NULL OR u.id = ANY($2) AS members, $3::uuid[] IS NULL OR u.id = ANY($3) AS bills, h.billed_by,
             ($3::uuid[] IS NULL OR u.id = ANY($3)) AND h.billed_by IN ('harbor', 'some_members') AS here
           FROM unnest($1::uuid[]) WITH ORDINALITY u (id, n) JOIN ", billed_by!(), " h ON h.club_id = u.id) x
         JOIN platform.club r ON r.id = x.id
         LEFT JOIN (SELECT club_id, count(*) FILTER (WHERE state = 'active') AS active, count(*) FILTER (WHERE state = 'frozen') AS frozen
           FROM memberships.membership WHERE club_id = ANY($1) GROUP BY club_id) m ON m.club_id = r.id
         LEFT JOIN (SELECT club_id, count(DISTINCT person_id) AS n FROM billing.owing WHERE open_minor > 0 AND club_id = ANY($1) GROUP BY club_id) o ON o.club_id = r.id
         LEFT JOIN ", late!(" AND w.club_id = ANY($1)"), " d ON d.club_id = r.id
         LEFT JOIN (SELECT home_club_id, count(*) AS n FROM people.listed WHERE lacks_way AND home_club_id = ANY($1) GROUP BY home_club_id) w ON w.home_club_id = r.id
         LEFT JOIN ", billed_monthly!("$4"), " b ON b.club_id = r.id AND b.currency = r.currency
         ORDER BY x.n"),
    )
    .bind(ids)
    .bind(caller.clubs_or_none("people.read"))
    .bind(caller.clubs_or_none("billing.read"))
    .bind(asked.today())
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ClubPage { rows, place }))
}

/// Places spread over the list of clubs, for moving through it quickly.
#[utoipa::path(get, path = "/v1/clubs/marks", operation_id = "markClubs", tag = "Clubs", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = CLUBS.read(&mut *app.pool.acquire().await?, &ask, answers_for(&caller, &ask)?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}
