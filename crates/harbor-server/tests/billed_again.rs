//! What a file can do to days that were billed.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, membership, month, world};
use chrono::{Days, Months, NaiveDate};
use common::{actor, app, folder};
use harbor::imports::run_folder;
use sqlx::PgPool;

fn files(w_starts: NaiveDate, through: &str, freeze: Option<(NaiveDate, NaiveDate)>, id: &str) -> harbor_core::check::Folder {
    let mut all = vec![
        ("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n".to_string()),
        ("people", "id,first_name,last_name,birth_date\nPa0,Ada0,Mossa,1980-02-03\n".to_string()),
        ("plans", "id,name,billing_cadence\nLa,One Club,monthly\n".to_string()),
        (
            "memberships",
            format!(
                "id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n{id},La,Ca,Pa0,active,{w_starts},{through},129.00,USD\n"
            ),
        ),
        ("membership_people", format!("id,membership_id,person_id\nMPa0,{id},Pa0\n")),
    ];
    if let Some((from, to)) = freeze {
        all.push(("freezes", format!("id,membership_id,starts_on,ends_on\nF1,{id},{from},{to}\n")));
    }
    folder(&all.iter().map(|(n, t)| (*n, t.as_str())).collect::<Vec<_>>())
}

async fn took(w: &World) -> String {
    let lines: Vec<String> = sqlx::query_scalar(
        "SELECT i.kind || ' ' || l.period_start || ' to ' || l.period_end || ' ' || l.net_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.period_start IS NOT NULL ORDER BY i.created_at",
    )
    .fetch_all(&w.pool)
    .await
    .unwrap();
    format!("took {} lines {lines:?}", w.provider_took().await)
}

async fn one(pool: PgPool, bill_first: bool, overwrite: bool, which: &str) {
    let w = world(app(pool), &["good"]).await;
    let (first, last) = month();
    let starts = first - Months::new(5);
    let earlier = first - Months::new(1) - Days::new(1);
    if bill_first {
        w.billed().await;
    }
    let mut said = format!("{which}: before {}", took(&w).await);
    let loads = match which {
        "earlier" => vec![files(starts, &earlier.to_string(), None, "Ma0")],
        "empty" => vec![files(starts, "", None, "Ma0")],
        "start later" => vec![files(first + Days::new(9), "", None, "Ma0")],
        "freeze then not" => vec![
            files(starts, &(first - Days::new(1)).to_string(), Some((first, last)), "Ma0"),
            files(starts, &(first - Days::new(1)).to_string(), Some((first - Months::new(4), first - Months::new(3))), "Ma0"),
        ],
        "other number" => vec![files(starts, &(first - Days::new(1)).to_string(), None, "Ma9")],
        _ => unreachable!(),
    };
    for (n, f) in loads.iter().enumerate() {
        let done = run_folder(&w.app, f, "again", overwrite, &actor()).await.unwrap();
        let counts: Vec<String> = done.counts.iter().map(|c| format!("{} new{} upd{} kept{} ref{}", c.file, c.created, c.updated, c.kept, c.refused)).collect();
        let runs: Vec<String> = sqlx::query_scalar("SELECT area || ' ' || runner FROM platform.run_by").fetch_all(&w.pool).await.unwrap();
        said += &format!("\n  load {n} {} {counts:?} runs {runs:?}", done.state);
        let through: Vec<Option<NaiveDate>> = sqlx::query_scalar("SELECT billed_through FROM memberships.membership").fetch_all(&w.pool).await.unwrap();
        said += &format!("\n  billed through {through:?}");
        let run = w.looked(false).await;
        w.say_start(run).await;
        let ended = harbor::billing::runs::bill(&w.app, run, None).await;
        said += &format!("\n  run {ended:?} {}", took(&w).await);
    }
    let _ = membership;
    panic!("{said}");
}

macro_rules! cases { ($($name:ident $bill:expr, $over:expr, $which:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { one(pool, $bill, $over, $which).await }
)* } }
cases! {
    a_earlier_after true, true, "earlier";
    b_earlier_after_plain true, false, "earlier";
    c_earlier_never_billed false, false, "earlier";
    d_empty_after true, true, "empty";
    e_empty_never_billed false, false, "empty";
    f_start_later true, true, "start later";
    g_freeze true, true, "freeze then not";
    h_other_number true, false, "other number";
}
