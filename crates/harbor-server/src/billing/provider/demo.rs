//! A provider that is only pretend, for looking around and for tests. No money moves.
//! It keeps its own books in files, so it remembers a charge that Harbor never heard about.
//! What a stored way to pay is called decides how it behaves:
//!
//! | Its reference holds | What happens |
//! | --- | --- |
//! | `declined` | declined, and trying later may work |
//! | `stolen` | declined for good |
//! | `expired` | declined for good, because the card has expired |
//! | `timeout` | charged, and the answer is lost on the way back |
//! | `lost` | the request is lost on the way there, and nothing is charged |
//! | `silent` | charged, and it will not say so until it sends its notice |
//! | `wrong` | takes 1.00 less than it was asked for |
//! | `pending` | on its way, as a bank payment is |
//! | `norefund` | refunds fail |

use std::collections::{BTreeMap, HashMap};

use chrono::{Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    About, Answer, Charge, Found, FoundBack, Notice, Outcome, PageNow, PayPage, Payout, PayoutLine, Provider, Refund, RefundOutcome, Since, StorePage,
    hmac_sha256, same,
};
use crate::files::Files;

pub struct Demo<'a> {
    pub files: &'a Files,
    /// What notices for this account are signed with. Empty for a question that is no notice.
    pub key: &'a str,
}

const CHARGES: &str = "payments/demo/charges";
const REFUNDS: &str = "payments/demo/refunds";

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    provider_ref: String,
    amount_minor: i64,
    currency: String,
    on: NaiveDate,
    token: String,
    /// `paid`, `pending` or `declined`.
    state: String,
    /// The payment that a refund gives back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<String>,
}

impl Demo<'_> {
    async fn kept(&self, folder: &str, reference: Uuid) -> anyhow::Result<Option<Kept>> {
        Ok(match self.files.get(&format!("{folder}/{reference}.json")).await? {
            Some(bytes) => Some(serde_json::from_slice(&bytes)?),
            None => None,
        })
    }

    async fn keep(&self, folder: &str, reference: Uuid, kept: &Kept) -> anyhow::Result<()> {
        self.files.put(&format!("{folder}/{reference}.json"), serde_json::to_vec(kept)?).await
    }

    async fn take(&self, c: &Charge) -> anyhow::Result<Answer> {
        // The same reference again gets the first answer, as with any provider worth using.
        if let Some(kept) = self.kept(CHARGES, c.reference).await? {
            return Ok(said(&kept));
        }
        let has = |word: &str| c.token.contains(word);
        if has("lost") {
            return Ok(silence());
        }
        let state = if has("declined") || has("stolen") || has("expired") {
            "declined"
        } else if has("pending") {
            "pending"
        } else {
            "paid"
        };
        let kept = Kept {
            provider_ref: format!("demo_{}", c.reference.simple()),
            amount_minor: if has("wrong") { (c.amount_minor - 100).max(1) } else { c.amount_minor },
            currency: c.currency.clone(),
            on: Utc::now().date_naive(),
            token: c.token.clone(),
            state: state.into(),
            of: None,
        };
        self.keep(CHARGES, c.reference, &kept).await?;
        crate::billing::stops::here().await;
        Ok(if has("timeout") || has("silent") { silence() } else { said(&kept) })
    }

    async fn give_back(&self, r: &Refund) -> anyhow::Result<Answer> {
        let provider_ref = format!("demo_re_{}", r.reference.simple());
        if self.kept(REFUNDS, r.reference).await?.is_some() {
            return Ok(Answer::Refund(RefundOutcome::Done { provider_ref }));
        }
        let charge = r.payment_ref.strip_prefix("demo_").and_then(|id| Uuid::parse_str(id).ok());
        let token = match charge {
            Some(id) => self.kept(CHARGES, id).await?.map(|k| k.token).unwrap_or_default(),
            None => String::new(),
        };
        if token.contains("norefund") {
            return Ok(Answer::Refund(RefundOutcome::Failed { provider_ref: None, why: "The card is closed.".into() }));
        }
        let kept = Kept {
            provider_ref: provider_ref.clone(),
            amount_minor: r.amount_minor,
            currency: r.currency.clone(),
            on: Utc::now().date_naive(),
            token: token.clone(),
            state: "paid".into(),
            of: Some(r.payment_ref.clone()),
        };
        self.keep(REFUNDS, r.reference, &kept).await?;
        crate::billing::stops::here().await;
        Ok(if token.contains("timeout") { silence() } else { Answer::Refund(RefundOutcome::Done { provider_ref }) })
    }

    async fn list_since(&self, since: NaiveDate) -> anyhow::Result<Answer> {
        let mut found = Vec::new();
        for key in self.files.list(CHARGES).await? {
            let Some(reference) = key.rsplit('/').next().and_then(|name| name.strip_suffix(".json")).and_then(|id| id.parse().ok()) else { continue };
            let Some(kept) = self.kept(CHARGES, reference).await? else { continue };
            let Answer::Charge(outcome) = said(&kept) else { continue };
            if kept.on >= since {
                found.push(Found {
                    reference,
                    payer: None,
                    token: Some(kept.token.clone()),
                    kind: "card".into(),
                    amount_minor: kept.amount_minor,
                    currency: kept.currency.clone(),
                    created_at: kept.on.and_time(chrono::NaiveTime::MIN).and_utc(),
                    outcome,
                });
            }
        }
        Ok(Answer::Since { found, refunds: Vec::new(), next: None })
    }

    async fn refunds_since(&self, since: NaiveDate) -> anyhow::Result<Answer> {
        let mut refunds = Vec::new();
        for key in self.files.list(REFUNDS).await? {
            let Some(reference) = key.rsplit('/').next().and_then(|name| name.strip_suffix(".json")).and_then(|id| id.parse().ok()) else { continue };
            let Some(kept) = self.kept(REFUNDS, reference).await? else { continue };
            let Some(payment_ref) = kept.of.filter(|_| kept.on >= since) else { continue };
            refunds.push(FoundBack {
                reference: Some(reference),
                payment: None,
                payment_ref,
                provider_ref: kept.provider_ref.clone(),
                amount_minor: kept.amount_minor,
                currency: kept.currency,
                created_at: kept.on.and_time(chrono::NaiveTime::MIN).and_utc(),
                outcome: RefundOutcome::Done { provider_ref: kept.provider_ref },
            });
        }
        Ok(Answer::Since { found: Vec::new(), refunds, next: None })
    }

    /// One payout for each day that had charges, arriving the day after.
    async fn paid_out(&self, since: NaiveDate, until: NaiveDate) -> anyhow::Result<Vec<Payout>> {
        let mut days: BTreeMap<(NaiveDate, String), Vec<PayoutLine>> = BTreeMap::new();
        for (folder, kind, sign) in [(CHARGES, "payment", 1), (REFUNDS, "refund", -1)] {
            for key in self.files.list(folder).await? {
                let Some(bytes) = self.files.get(&key).await? else { continue };
                let Ok(kept) = serde_json::from_slice::<Kept>(&bytes) else { continue };
                let arrives = kept.on + Days::new(1);
                if kept.state != "paid" || arrives < since || arrives > until {
                    continue;
                }
                let fee = if sign > 0 { harbor_core::tax::part(kept.amount_minor, 26, 1000) + 10 } else { 0 };
                days.entry((arrives, kept.currency.clone())).or_default().push(PayoutLine {
                    what: None,
                    line_ref: kept.provider_ref.clone(),
                    kind: kind.into(),
                    provider_ref: Some(kept.provider_ref),
                    payment_ref: None,
                    gross_minor: sign * kept.amount_minor,
                    fee_minor: fee,
                });
            }
        }
        Ok(days
            .into_iter()
            .map(|((arrived_on, currency), mut lines)| {
                lines.sort_by(|a, b| a.line_ref.cmp(&b.line_ref));
                let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
                Payout { provider_ref: format!("demo_po_{arrived_on}_{}", currency.to_lowercase()), arrived_on, net_minor, currency, lines }
            })
            .collect())
    }
}

fn closed(page: &PayPage) -> String {
    format!("payments/demo/closed/{}", page.reference)
}

fn silence() -> Answer {
    Answer::Unknown { why: "The provider did not answer in time.".into() }
}

fn said(kept: &Kept) -> Answer {
    let provider_ref = kept.provider_ref.clone();
    Answer::Charge(match kept.state.as_str() {
        "paid" => Outcome::Paid { provider_ref, amount_minor: kept.amount_minor, currency: kept.currency.clone() },
        "pending" => Outcome::Pending { provider_ref },
        _ => {
            let (code, text) = if kept.token.contains("stolen") {
                ("stolen_card", "The card was reported stolen.")
            } else if kept.token.contains("expired") {
                ("expired_card", "The card has expired.")
            } else {
                ("insufficient_funds", "There was not enough money in the account.")
            };
            Outcome::Declined { provider_ref: Some(provider_ref), code: code.into(), text: text.into() }
        }
    })
}

fn told(answer: anyhow::Result<Answer>) -> Answer {
    answer.unwrap_or_else(|e| Answer::Unknown { why: format!("{e:#}") })
}

impl Provider for Demo<'_> {
    async fn charge(&self, c: &Charge) -> Answer {
        told(self.take(c).await)
    }
    async fn charge_state(&self, c: &Charge) -> Answer {
        if c.token.contains("silent") {
            return silence();
        }
        told(self.kept(CHARGES, c.reference).await.map(|kept| kept.as_ref().map_or(Answer::Charge(Outcome::Never), said)))
    }
    async fn find_charge(&self, c: &Charge) -> Answer {
        self.charge_state(c).await
    }
    async fn find_refund(&self, r: &Refund) -> Answer {
        self.refund_state(r).await
    }
    async fn refund(&self, r: &Refund) -> Answer {
        told(self.give_back(r).await)
    }
    async fn refund_state(&self, r: &Refund) -> Answer {
        told(
            self.kept(REFUNDS, r.reference)
                .await
                .map(|kept| Answer::Refund(kept.map_or(RefundOutcome::Never, |k| RefundOutcome::Done { provider_ref: k.provider_ref }))),
        )
    }
    async fn store_page(&self, page: &StorePage) -> Answer {
        Answer::Page { url: format!("/billing/pretend/{}", page.reference), provider_ref: format!("demo_page_{}", page.reference.simple()) }
    }
    async fn pay_page(&self, page: &PayPage) -> Answer {
        Answer::Page { url: format!("/billing/pretend-pay/{}", page.reference), provider_ref: format!("demo_page_{}", page.reference.simple()) }
    }
    async fn pay_page_state(&self, page: &PayPage) -> Answer {
        told(self.files.get(&closed(page)).await.map(|f| Answer::PageNow(if f.is_some() { PageNow::Closed } else { PageNow::Open })))
    }
    async fn pay_page_close(&self, page: &PayPage) -> Answer {
        told(self.files.put(&closed(page), Vec::new()).await.map(|()| Answer::PageNow(PageNow::Closed)))
    }
    async fn since(&self, s: &Since) -> Answer {
        let since = s.since.date_naive();
        told(if s.refunds { self.refunds_since(since).await } else { self.list_since(since).await })
    }
    async fn payouts(&self, since: NaiveDate, until: NaiveDate) -> Answer {
        match self.paid_out(since, until).await {
            Ok(payouts) => Answer::Payouts(payouts),
            Err(e) => Answer::Unknown { why: format!("{e:#}") },
        }
    }
    /// The body is a notice in Harbor's own words, signed with the key of the account.
    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer {
        let sent = headers.get("x-demo-signature").map(String::as_str).unwrap_or_default();
        if self.key.is_empty() || !same(sent.as_bytes(), sign(self.key, body).as_bytes()) {
            return Answer::refused("The signature is not right.");
        }
        let Ok(v) = serde_json::from_slice::<Value>(body) else { return Answer::refused("The notice could not be read.") };
        match serde_json::from_value::<Notice>(v.clone()) {
            Ok(notice) => Answer::Notices(vec![notice]),
            Err(_) => Answer::Notices(vec![Notice {
                id: v.get("id").and_then(Value::as_str).map_or_else(|| crate::auth::hash(&json!(v).to_string()), Into::into),
                kind: "other".into(),
                about: About::Other,
                seen: Default::default(),
            }]),
        }
    }
}

/// The signature the demo provider puts on a notice.
pub fn sign(key: &str, body: &[u8]) -> String {
    hex::encode(hmac_sha256(key.as_bytes(), body))
}
