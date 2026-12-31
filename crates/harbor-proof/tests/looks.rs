//! What the database holds at each step when a last day moves after a decision.
use anyhow::Result;
use chrono::Datelike;
use harbor_proof::world::{Member, World};

async fn says(w: &World, step: &str) -> Result<()> {
    println!("AT {step}, {}", w.today()?);
    let sql = "SELECT 'item ' || i.state || ' of run ' || r.period_start || ' ' || r.state || ' left_over ' || coalesce(r.left_over::text, '-') || ' note ' || coalesce(i.note, '-') FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.account_id = $1::uuid
        UNION ALL SELECT 'missed ' || d.first_day || ' to ' || d.last_day || ' ' || coalesce(d.how, 'OPEN') FROM billing.missed_days d JOIN memberships.membership m ON m.id = d.membership_id WHERE m.account_id = $1::uuid
        UNION ALL SELECT 'billed ' || d.first_day || ' to ' || d.last_day || ' ' || coalesce(d.amount_minor::text, '-') FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id WHERE m.account_id = $1::uuid
        UNION ALL SELECT 'membership ends ' || coalesce(ends_on::text, 'never') || ' billed_through ' || coalesce(billed_through::text, '-') FROM memberships.membership WHERE account_id = $1::uuid";
    let rows: Vec<Option<String>> = sqlx::query_scalar(sql).bind(w.account(1)).fetch_all(&w.pool).await?;
    for r in rows.into_iter().flatten() {
        println!("   {r}");
    }
    println!("   list {:?}", w.not_billed().await?);
    println!("   billed in all {}, taken {}", w.billed_in_all(w.account(1)).await?, w.took(1).await?);
    Ok(())
}

async fn until_month(w: &mut World, month: u32) -> Result<()> {
    while w.today()?.month() < month {
        w.days(1).await?;
    }
    Ok(())
}

enum Ten {
    Billed,
    LetGo,
    Undecided,
}

async fn decided(ten: Ten) -> Result<World> {
    let mut w = World::with_one_left_out().await?;
    says(&w, "left out").await?;
    w.last_day(1, Some("2031-03-10".parse()?)).await?;
    let one = w.waits_for(1).await?;
    says(&w, "the tenth is the last day").await?;
    match ten {
        Ten::Billed => w.is_billed_and_paid(&one[0]).await?,
        Ten::LetGo => w.is_given_up(&one[0]).await?,
        Ten::Undecided => {}
    }
    says(&w, "decided").await?;
    Ok(w)
}

/// They leave for good on the twentieth. The runs of three more months follow.
async fn leaves(ten: Ten, april_first: bool) -> Result<()> {
    let mut w = decided(ten).await?;
    if april_first {
        w.bill_month("2031-04-01".parse()?).await?;
        says(&w, "April billed ahead").await?;
    }
    w.last_day(1, Some("2031-03-20".parse()?)).await?;
    says(&w, "until the twentieth").await?;
    for month in 4..=6 {
        until_month(&mut w, month).await?;
        says(&w, "a month has begun").await?;
        w.bill().await?;
        says(&w, "this month billed").await?;
    }
    Ok(())
}

/// April is billed ahead while the tenth is the last day, and then they stay.
async fn stays_after_april(ten: Ten) -> Result<()> {
    let mut w = decided(ten).await?;
    w.bill_month("2031-04-01".parse()?).await?;
    says(&w, "April billed ahead").await?;
    w.last_day(1, None).await?;
    says(&w, "stays").await?;
    for month in 4..=5 {
        until_month(&mut w, month).await?;
        says(&w, "a month has begun").await?;
        w.bill().await?;
        says(&w, "this month billed").await?;
    }
    Ok(())
}

async fn goes(ten: Ten) -> Result<()> {
    let mut w = decided(ten).await?;
    w.last_day(1, None).await?;
    says(&w, "stays").await?;
    w.an_hour_goes_by().await?;
    says(&w, "an hour later").await?;
    w.days(1).await?;
    says(&w, "a night later").await?;
    w.bill().await?;
    says(&w, "March billed again").await?;
    until_month(&mut w, 4).await?;
    says(&w, "April has begun").await?;
    w.bill().await?;
    says(&w, "April billed").await
}

#[tokio::test]
async fn billed() -> Result<()> {
    goes(Ten::Billed).await
}

#[tokio::test]
async fn let_go() -> Result<()> {
    goes(Ten::LetGo).await
}

#[tokio::test]
async fn undecided() -> Result<()> {
    goes(Ten::Undecided).await
}

#[tokio::test]
async fn billed_then_gone() -> Result<()> {
    leaves(Ten::Billed, false).await
}

#[tokio::test]
async fn let_go_then_gone() -> Result<()> {
    leaves(Ten::LetGo, false).await
}

#[tokio::test]
async fn undecided_then_gone() -> Result<()> {
    leaves(Ten::Undecided, false).await
}

#[tokio::test]
async fn billed_then_april_then_gone() -> Result<()> {
    leaves(Ten::Billed, true).await
}

#[tokio::test]
async fn billed_then_april_then_stays() -> Result<()> {
    stays_after_april(Ten::Billed).await
}

#[tokio::test]
async fn let_go_then_april_then_stays() -> Result<()> {
    stays_after_april(Ten::LetGo).await
}

/// No run left them out: ten days are billed by the run itself, and then they stay.
#[tokio::test]
async fn nobody_was_left_out() -> Result<()> {
    let mut w = World::open(vec![Member::card(); 3]).await?;
    w.last_day(1, Some("2031-03-10".parse()?)).await?;
    w.bill().await?;
    says(&w, "ten days billed by the run").await?;
    w.last_day(1, None).await?;
    says(&w, "stays").await?;
    until_month(&mut w, 4).await?;
    w.bill().await?;
    says(&w, "April billed").await
}
