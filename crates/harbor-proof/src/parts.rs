//! Payouts that Harbor reads page after page: what it was given, and what it has in its books at any moment.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::task::JoinHandle;

use crate::bank::Event;
use crate::payouts::{List, OfPayouts, PageAsked};
use crate::places::Places;
use crate::world::{World, setting};

/// What a line that nobody at the provider told is called: the difference between a payout and its lines.
const DIFFERENCE: &str = "rest";

impl World {
    pub async fn of_payouts(&self, what: OfPayouts) -> Result<()> {
        self.keeps_waiting(match what {
            OfPayouts::Stands { .. } => Some(true),
            OfPayouts::GoesOn => Some(false),
            _ => None,
        });
        self.bank(Event::Payouts(what)).await
    }

    /// Every page of payouts or of their lines that Harbor asked for, in their order.
    pub async fn pages_asked(&self) -> Result<Vec<PageAsked>> {
        self.provider_side().pages().await
    }

    /// The notices that wait go out while the story goes on. Harbor may answer them late, or never when the power goes.
    pub fn word_goes_out(&self) -> JoinHandle<Result<()>> {
        let (provider, letters) = (self.provider_side(), self.letters());
        tokio::spawn(async move { provider.delivers(&letters).await.map(drop) })
    }

    /// Does this and gives the most memory, in megabytes, that one Harbor program had at any time meanwhile.
    pub async fn with_the_memory_it_took<T>(&self, does: impl Future<Output = Result<T>>) -> Result<(T, u64)> {
        let mut most = 0;
        let mut does = std::pin::pin!(does);
        let done = loop {
            tokio::select! {
                done = &mut does => break done?,
                () = tokio::time::sleep(Duration::from_millis(200)) => most = most.max(memory()?),
            }
        };
        most = most.max(memory()?);
        ensure!(most > 0, "no Harbor program was seen, so nothing was measured");
        Ok((done, most))
    }
}

/// The most memory that one of the programs under test had so far, as the system counted it.
fn memory() -> Result<u64> {
    let harbor = std::fs::canonicalize(setting("PROOF_HARBOR")?)?;
    let folder = harbor.parent().context("a program stands in a folder")?;
    let mut most = 0;
    for one in std::fs::read_dir("/proc").context("the memory of a program can only be read on Linux")? {
        let place = one?.path();
        // A program can end while it is looked at.
        let Ok(program) = std::fs::read_link(place.join("exe")) else { continue };
        if !program.starts_with(folder)
            || !program.file_name().is_some_and(|n| n.to_string_lossy().contains("harbor") && !n.to_string_lossy().contains("proof"))
        {
            continue;
        }
        let Ok(status) = std::fs::read_to_string(place.join("status")) else { continue };
        let kilobytes = status.lines().find_map(|l| l.strip_prefix("VmHWM:")?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
        most = most.max(kilobytes.unwrap_or(0) / 1_024);
    }
    Ok(most)
}

impl Places {
    /// Waits until somebody has asked for this page again and stands there.
    pub async fn somebody_waits_for(&self, list: List, page: usize, before: usize) -> Result<()> {
        for _ in 0..600 {
            if self.w.pages_asked().await?.iter().skip(before).any(|a| (a.list, a.page) == (list, page)) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // A payout of which a page was never read may stand in the books already, and that says more.
        self.payouts_are_whole(false).await?;
        bail!("nobody asked for page {page} of {list:?}, so this story shows nothing: {:?}", self.w.pages_asked().await?)
    }

    /// Every line that the provider told of is in the books once with its sums, or waits once for a person, and what the bank got
    /// is what was paid out. While payouts are still being read, those that are in the books at all have to be there whole.
    pub async fn payouts_are_whole(&self, all_are_there: bool) -> Result<()> {
        let book = self.w.book().await?;
        let mut there: BTreeMap<String, BTreeMap<String, Vec<(i64, i64)>>> = BTreeMap::new();
        for p in &book.payouts {
            let lines = there.entry(p.name()).or_default();
            for (line, amount, fee) in book.told_of(p) {
                lines.entry(line).or_default().push((amount, fee));
            }
            if p.differs != 0 {
                lines.entry(DIFFERENCE.into()).or_default().push((p.differs, 0));
            }
        }
        let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
            "SELECT o.provider_ref, l.line_ref, l.gross_minor, l.fee_minor FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id
             UNION ALL SELECT s.provider_ref, l.line_ref, l.gross_minor, l.fee_minor FROM billing.shared_line l JOIN billing.shared_payout s ON s.id = l.shared_payout_id
               WHERE l.provider_account_id IS NULL",
        )
        .fetch_all(&self.w.pool)
        .await?;
        let mut here: BTreeMap<String, BTreeMap<String, Vec<(i64, i64)>>> = BTreeMap::new();
        for (payout, line, amount, fee) in rows {
            here.entry(payout).or_default().entry(line).or_default().push((amount, fee));
        }
        for (payout, lines) in &here {
            let told = there.get(payout).with_context(|| format!("Harbor has a payout that never was: {payout}"))?;
            let odd: Vec<_> = lines.iter().filter(|(line, sums)| told.get(*line) != Some(sums)).take(5).collect();
            let gone: Vec<_> = told.iter().filter(|(line, _)| !lines.contains_key(*line)).take(5).collect();
            ensure!(
                odd.is_empty() && gone.is_empty(),
                "A PAYOUT IS IN THE BOOKS AS IT NEVER WAS: {payout} has {} lines and {} were told. Too often or with other sums: {odd:?}. Missing: {gone:?}",
                lines.len(),
                told.len()
            );
        }
        if all_are_there {
            let missing: Vec<_> = there.keys().filter(|p| !here.contains_key(*p)).collect();
            ensure!(missing.is_empty(), "{} payouts are not in the books: {:?}", missing.len(), &missing[..missing.len().min(5)]);
        }
        let sums: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT provider_ref, sum(net)::bigint, max(times) FROM (
               SELECT o.provider_ref, o.net_minor AS net, count(*) OVER (PARTITION BY o.provider_ref, v.club_id) AS times
                 FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id
               UNION ALL SELECT s.provider_ref, l.gross_minor - l.fee_minor, 1 FROM billing.shared_line l JOIN billing.shared_payout s ON s.id = l.shared_payout_id
                 WHERE l.provider_account_id IS NULL) x GROUP BY 1",
        )
        .fetch_all(&self.w.pool)
        .await?;
        for (payout, net, times) in &sums {
            let paid = book.payouts.iter().find(|p| p.name() == *payout).context("a payout that never was")?;
            ensure!(*times == 1, "a club has {payout} {times} times");
            ensure!(*net == book.net(paid), "{payout} came to {}, and Harbor has {net}", book.net(paid));
        }
        let (bank, waits): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT coalesce(sum(amount_minor), 0) FROM billing.ledger_entry WHERE ledger_code = 'bank')::bigint,
               (SELECT coalesce(sum(gross_minor - fee_minor), 0) FROM billing.shared_line WHERE provider_account_id IS NULL)::bigint",
        )
        .fetch_one(&self.w.pool)
        .await?;
        let net: i64 = sums.iter().map(|s| s.1).sum();
        ensure!(bank + waits == net, "the bank got {net}. The books have {bank}, and {waits} waits for a person");
        // What names something that Harbor did itself has its place, at the club that did it.
        let lost: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT l.line_ref, l.provider_ref, l.problem FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
             CROSS JOIN LATERAL (SELECT p.club_id FROM billing.payment p LEFT JOIN billing.refund r ON r.payment_id = p.id LEFT JOIN billing.dispute d ON d.payment_id = p.id
               WHERE l.provider_ref IN (p.provider_ref, r.provider_ref, d.provider_ref) LIMIT 1) its
             WHERE l.problem IS NOT NULL OR its.club_id <> v.club_id",
        )
        .fetch_all(&self.w.pool)
        .await?;
        ensure!(lost.is_empty(), "these are about what Harbor did itself, and have no place or the wrong one: {lost:?}");
        Ok(())
    }

    /// Waits until every payout is in the books, for as long as an answer of the provider may take and then some.
    pub async fn until_payouts_are_whole(&self) -> Result<()> {
        let until = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            self.payouts_are_whole(false).await?;
            match self.payouts_are_whole(true).await {
                Err(why) if tokio::time::Instant::now() > until => return Err(why).context("two minutes have passed"),
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
                Ok(()) => return Ok(()),
            }
        }
    }

    /// How many payouts are in the books, or wait there in part.
    pub async fn payouts_in_the_books(&self) -> Result<usize> {
        let sql = "SELECT (SELECT count(DISTINCT provider_ref) FROM (SELECT provider_ref FROM billing.payout UNION SELECT provider_ref FROM billing.shared_payout) x)";
        Ok(usize::try_from(sqlx::query_scalar::<_, i64>(sql).fetch_one(&self.w.pool).await?)?)
    }
}
