//! Stripe, written against its public documentation for the API version below.
//! It has not been tried with a real account.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    About, Answer, BY_LOOKING, Charge, Found, FoundBack, Keys, Lists, Missed, Notice, Outcome, PageNow, PayPage, Payout, PayoutLine, Provider, Refund,
    RefundOutcome, Reply, Since, StorePage, Whom, hmac_sha256, same, send, text,
};
use crate::files::Files;

const VERSION: &str = "2026-12-16.endive";
pub const HOST: &str = "https://api.stripe.com/v1";
/// Stripe forgets a key after 24 hours. Before that, the same charge sent again is taken once at most. Whether it may still
/// be taken at all is asked before a question leaves.
const KEY_LASTS: Duration = Duration::hours(23);
/// How old a signed notice may be.
const TOLERANCE: i64 = 300;

/// What is looked for in Stripe's own list. How a charge ended is asked for each charge that has no end here.
const LOOKED_FOR: &[&str] = &[
    "refund.created",
    "refund.updated",
    "refund.failed",
    "charge.dispute.created",
    "charge.dispute.updated",
    "charge.dispute.closed",
    "radar.early_fraud_warning.created",
    "checkout.session.completed",
    "payment_method.automatically_updated",
    "payment_method.updated",
    "payment_method.detached",
];

/// One look reads for this long and leaves the rest to the next one, so that it ends before the function that asks does.
const ONE_LOOK: std::time::Duration = std::time::Duration::from_secs(120);

/// How many payments of a list one answer holds at most.
const ONE_PIECE: usize = 1000;

/// What Harbor reads, by Stripe's names. An address at Stripe is told only what was chosen for it.
pub const EVENTS: &[&str] = &[
    "payment_intent.succeeded",
    "payment_intent.payment_failed",
    "payment_intent.processing",
    "payment_intent.canceled",
    "refund.created",
    "refund.updated",
    "refund.failed",
    "charge.dispute.created",
    "charge.dispute.updated",
    "charge.dispute.closed",
    "radar.early_fraud_warning.created",
    "checkout.session.completed",
    "payment_method.automatically_updated",
    "payment_method.updated",
    "payment_method.detached",
    "payout.paid",
];

pub struct Stripe<'a> {
    pub keys: Keys,
    pub http: reqwest::Client,
    pub host: String,
    pub files: &'a Files,
    /// When Harbor was given the notice that is read, in seconds.
    pub came_at: i64,
}

/// Where money was asked for, kept from before the first request. Accounts of one organization can share payers and
/// their cards, and none knows what another was asked: the same question there would take the money again.
#[derive(Serialize, Deserialize)]
struct AskedAt {
    /// A print of the key, which cannot be turned back into it.
    key: String,
    /// Stripe's own id for the account, with live or test. None when the key may not read it.
    account: Option<String>,
    /// Whether nothing was asked before this was written down.
    from_the_start: bool,
}

type Form = Vec<(&'static str, String)>;

fn charge_form(c: &Charge) -> Form {
    let method = if c.kind == "bank" { "us_bank_account" } else { "card" };
    let mut form = vec![
        ("amount", c.amount_minor.to_string()),
        ("currency", c.currency.to_lowercase()),
        ("payment_method", c.token.clone()),
        ("payment_method_types[]", method.into()),
        ("confirm", "true".into()),
        ("off_session", "true".into()),
        ("metadata[harbor_payment]", c.reference.to_string()),
    ];
    if let Some(payer) = &c.payer {
        form.push(("customer", payer.clone()));
    }
    form
}

fn refund_form(r: &Refund) -> Form {
    vec![("payment_intent", r.payment_ref.clone()), ("amount", r.amount_minor.to_string()), ("metadata[harbor_refund]", r.reference.to_string())]
}

/// What Stripe calls a card, or a debit from a bank account in this currency.
fn allowed(kind: &str, currency: &str) -> &'static str {
    match (kind, currency) {
        ("bank", "USD") => "us_bank_account",
        ("bank", "GBP") => "bacs_debit",
        ("bank", "CAD") => "acss_debit",
        ("bank", _) => "sepa_debit",
        _ => "card",
    }
}

fn pay_form(p: &PayPage) -> Form {
    let id = p.reference.to_string();
    vec![
        ("mode", "payment".into()),
        ("line_items[0][quantity]", "1".into()),
        ("line_items[0][price_data][currency]", p.currency.to_lowercase()),
        ("line_items[0][price_data][unit_amount]", p.amount_minor.to_string()),
        ("line_items[0][price_data][product_data][name]", "What you owe your club".into()),
        ("payment_method_types[0]", allowed(&p.kind, &p.currency).into()),
        ("payment_intent_data[metadata][harbor_payment]", id.clone()),
        ("metadata[harbor_payment]", id),
        ("expires_at", p.ends_at().timestamp().to_string()),
        ("success_url", p.return_url.clone()),
        ("cancel_url", p.return_url.clone()),
    ]
}

fn page_form(p: &StorePage) -> Form {
    let id = p.reference.to_string();
    let mut form = vec![
        ("mode", "setup".into()),
        ("currency", p.currency.to_lowercase()),
        ("client_reference_id", id.clone()),
        ("metadata[harbor_setup]", id),
        ("success_url", p.return_url.clone()),
        ("cancel_url", p.return_url.clone()),
    ];
    form.push(("payment_method_types[0]", allowed(&p.kind, &p.currency).into()));
    form.push(match &p.payer {
        Some(payer) => ("customer", payer.clone()),
        None => ("customer_creation", "always".into()),
    });
    form
}

fn our(v: &Value, name: &str) -> Option<Uuid> {
    text(v, &format!("/metadata/{name}")).and_then(|t| t.parse().ok())
}

fn declined(error: &Value, provider_ref: Option<String>) -> Outcome {
    let code = text(error, "/decline_code").or_else(|| text(error, "/code")).unwrap_or_else(|| "declined".into());
    Outcome::Declined { provider_ref, text: text(error, "/message").unwrap_or_else(|| "The bank said no.".into()), code }
}

/// How a page stands, by the session with its payment in it.
///
/// Stripe says that "No further processing will occur" on an expired session (docs.stripe.com/api/checkout/sessions/object),
/// that its payment is only made once somebody confirms (docs.stripe.com/changelog/2022-08-01/deferred-paymentintent-checkout-session),
/// and that a canceled one takes no more tries (docs.stripe.com/payments/paymentintents/lifecycle).
fn page_now(session: &Value) -> Answer {
    let payment = session.get("payment_intent");
    let none_named = payment.is_some_and(|p| p.is_null() || text(p, "/status").as_deref() == Some("canceled"));
    match (text(session, "/status").as_deref(), payment.filter(|v| v.is_object()).map(intent)) {
        (_, Some(Answer::Charge(paid @ Outcome::Paid { .. }))) => Answer::Charge(paid),
        (_, Some(Answer::Charge(Outcome::Pending { .. }))) => Answer::PageNow(PageNow::Paying),
        (Some("open"), _) => Answer::PageNow(PageNow::Open),
        (Some("expired"), _) => Answer::PageNow(if none_named { PageNow::Ended } else { PageNow::Closed }),
        // A bank account can still wait for its owner to confirm it, and be charged then.
        (Some("complete"), Some(Answer::Charge(Outcome::Declined { code, .. }))) if code == "authentication_required" => Answer::PageNow(PageNow::Paying),
        // The page is over, and the bank turned the payment down afterwards.
        (Some("complete"), Some(Answer::Charge(Outcome::Declined { .. }))) => Answer::PageNow(PageNow::Closed),
        (Some("complete"), _) => Answer::PageNow(PageNow::Done),
        _ => Answer::Unknown { why: "Stripe did not say how the page stands.".into() },
    }
}

/// How a PaymentIntent stands.
fn intent(v: &Value) -> Answer {
    let Some(provider_ref) = text(v, "/id") else { return Answer::Unknown { why: "Stripe's answer could not be read.".into() } };
    Answer::Charge(match text(v, "/status").as_deref() {
        Some("succeeded") => match (v.get("amount_received").and_then(Value::as_i64), text(v, "/currency")) {
            (Some(amount_minor), Some(currency)) => Outcome::Paid { provider_ref, amount_minor, currency: currency.to_uppercase() },
            _ => return Answer::Unknown { why: "Stripe did not say how much it took.".into() },
        },
        Some("processing") => Outcome::Pending { provider_ref },
        Some("requires_payment_method" | "canceled") => declined(v.get("last_payment_error").unwrap_or(&Value::Null), Some(provider_ref)),
        Some("requires_action" | "requires_confirmation") => Outcome::Declined {
            provider_ref: Some(provider_ref),
            code: "authentication_required".into(),
            text: "The bank wants the card holder to confirm this in person.".into(),
        },
        _ => return Answer::Unknown { why: "Stripe has not settled this yet.".into() },
    })
}

/// Whom a refusal is about, by Stripe's page on error codes. A code that can mean either is left out.
fn whom(status: u16, error: &Value) -> Whom {
    let named = |path| text(error, path).unwrap_or_default();
    match (status, named("/code").as_str(), named("/param").as_str()) {
        (_, "api_key_expired" | "platform_api_key_expired" | "secret_key_required" | "account_invalid" | "testmode_charges_only", _) => Whom::Club,
        (_, "tls_version_unsupported", _) => Whom::Club,
        (_, "capability_not_active" | "payment_method_unactivated" | "sepa_unsupported_account", _) => Whom::Kind,
        // Stripe holds the request back until somebody looks at the account.
        (_, "action_blocked" | "anomalous_money_movement_request" | "inactive_api_operation_confirmation_required", _) => Whom::Club,
        (_, "resource_missing", "payment_method" | "customer") => Whom::Payer,
        (401 | 403, ..) => Whom::Club,
        _ => Whom::Odd,
    }
}

/// A reply that is not a yes. Only one that says nothing was done may be taken as a no.
fn trouble(reply: &Reply) -> Answer {
    let error = reply.body.get("error").unwrap_or(&Value::Null);
    let message = text(error, "/message").unwrap_or_else(|| format!("Stripe answered {}.", reply.status));
    // An earlier request with this key reached Stripe, so this answer says nothing about what became of it.
    let known = text(error, "/type").as_deref() == Some("idempotency_error") || text(error, "/code").as_deref() == Some("idempotency_key_in_use");
    match reply.status {
        _ if known => Answer::Unknown { why: message },
        402 => Answer::Charge(declined(error, text(error, "/payment_intent/id"))),
        400 | 401 | 403 | 404 => Answer::Refused { about: whom(reply.status, error), why: message },
        _ => Answer::Unknown { why: message },
    }
}

fn read_charge(reply: &Reply) -> Answer {
    if reply.status == 200 { intent(&reply.body) } else { trouble(reply) }
}

fn created(v: &Value) -> Option<DateTime<Utc>> {
    v.get("created").and_then(Value::as_i64).and_then(|t| DateTime::from_timestamp(t, 0))
}

/// A payment in Stripe's list. Some(None) when it is not one of Harbor, and None when it could not be read.
fn listed(v: &Value) -> Option<Option<Found>> {
    let Some(reference) = our(v, "harbor_payment") else { return Some(None) };
    // What Stripe has not settled yet counts as on its way.
    let outcome = match intent(v) {
        Answer::Charge(outcome) => outcome,
        _ => Outcome::Pending { provider_ref: text(v, "/id")? },
    };
    Some(Some(Found {
        reference,
        payer: text(v, "/customer"),
        token: text(v, "/payment_method"),
        kind: if v.pointer("/payment_method_types/0").and_then(Value::as_str) == Some("card") { "card" } else { "bank" }.into(),
        amount_minor: v.get("amount").and_then(Value::as_i64)?,
        currency: text(v, "/currency")?.to_uppercase(),
        created_at: created(v)?,
        outcome,
    }))
}

/// The same for a refund, also one that somebody made at Stripe itself. One of no payment Harbor could have asked for is left out.
fn listed_refund(v: &Value) -> Option<Option<FoundBack>> {
    let Some(payment_ref) = text(v, "/payment_intent/id").or_else(|| text(v, "/payment_intent")) else { return Some(None) };
    let provider_ref = text(v, "/id")?;
    Some(Some(FoundBack {
        reference: our(v, "harbor_refund"),
        payment: v.get("payment_intent").and_then(|p| our(p, "harbor_payment")),
        payment_ref,
        amount_minor: v.get("amount").and_then(Value::as_i64)?,
        currency: text(v, "/currency")?.to_uppercase(),
        created_at: created(v)?,
        outcome: match refund_outcome(v) {
            Answer::Refund(outcome) => outcome,
            _ => RefundOutcome::Accepted { provider_ref: provider_ref.clone() },
        },
        provider_ref,
    }))
}

fn refund_outcome(v: &Value) -> Answer {
    let Some(provider_ref) = text(v, "/id") else { return Answer::Unknown { why: "Stripe's answer could not be read.".into() } };
    Answer::Refund(match text(v, "/status").as_deref() {
        // A pending refund has left the balance. A notice follows if it comes back.
        Some("succeeded" | "pending" | "requires_action") => RefundOutcome::Done { provider_ref },
        Some("failed" | "canceled") => RefundOutcome::Failed {
            provider_ref: Some(provider_ref),
            why: text(v, "/failure_reason").unwrap_or_else(|| "The bank did not take it.".into()).replace('_', " "),
        },
        _ => return Answer::Unknown { why: "Stripe has not settled this refund yet.".into() },
    })
}

fn read_refund(reply: &Reply) -> Answer {
    if reply.status == 200 {
        return refund_outcome(&reply.body);
    }
    match trouble(reply) {
        Answer::Charge(_) => Answer::refused("Stripe refused the refund."),
        // Stripe answers 400 when a refund is more than what is left, and nothing was given back.
        Answer::Refused { why, .. } if reply.status == 400 => Answer::Refund(RefundOutcome::Failed { provider_ref: None, why }),
        other => other,
    }
}

fn day(v: &Value, path: &str) -> Option<NaiveDate> {
    v.pointer(path).and_then(Value::as_i64).and_then(|t| DateTime::from_timestamp(t, 0)).map(|t| t.date_naive())
}

fn payout_line(v: &Value) -> Option<PayoutLine> {
    let kind = match text(v, "/type")?.as_str() {
        // The payout itself is a line on its own statement.
        "payout" => return None,
        "charge" | "payment" => "payment",
        "refund" | "payment_refund" | "refund_failure" | "payment_failure_refund" => "refund",
        "stripe_fee" | "stripe_fx_fee" | "tax_fee" => "fee",
        "adjustment" if text(v, "/source/object").as_deref() == Some("dispute") => "dispute",
        _ => "other",
    };
    let source = if kind == "payment" { text(v, "/source/payment_intent") } else { None };
    Some(PayoutLine {
        line_ref: text(v, "/id")?,
        kind: kind.into(),
        what: text(v, "/type").filter(|_| kind == "fee"),
        provider_ref: source.or_else(|| text(v, "/source/id")).or_else(|| text(v, "/source")),
        payment_ref: text(v, "/source/payment_intent"),
        gross_minor: v.get("amount")?.as_i64()?,
        fee_minor: v.get("fee")?.as_i64()?,
    })
}

fn signed(header: &str, body: &[u8], secret: &str, now: i64) -> bool {
    let parts: Vec<(&str, &str)> = header.split(',').filter_map(|p| p.trim().split_once('=')).collect();
    let Some(at) = parts.iter().find(|p| p.0 == "t").and_then(|p| p.1.parse::<i64>().ok()) else { return false };
    if secret.is_empty() || (now - at).abs() > TOLERANCE {
        return false;
    }
    let expected = hex::encode(hmac_sha256(secret.as_bytes(), &[format!("{at}.").as_bytes(), body].concat()));
    // While a secret is being replaced there is a signature for each one.
    parts.iter().any(|p| p.0 == "v1" && same(p.1.as_bytes(), expected.as_bytes()))
}

fn page(r: Reply) -> Answer {
    match (r.status, text(&r.body, "/url"), text(&r.body, "/id")) {
        (200, Some(url), Some(provider_ref)) => Answer::Page { url, provider_ref },
        (200, ..) => Answer::Unknown { why: "Stripe did not give a page.".into() },
        _ => trouble(&r),
    }
}

fn method_label(m: &Value) -> Option<(String, String, Option<NaiveDate>)> {
    if let Some(card) = m.get("card").filter(|c| c.is_object()) {
        let brand = text(card, "/display_brand").or_else(|| text(card, "/brand")).unwrap_or_else(|| "card".into()).replace('_', " ");
        let named = brand.chars().next().map(|c| c.to_uppercase().collect::<String>() + &brand[c.len_utf8()..]).unwrap_or_default();
        let (year, month) = (card.get("exp_year")?.as_i64()?, card.get("exp_month")?.as_i64()?);
        let first = NaiveDate::from_ymd_opt(year as i32, month as u32, 1)?;
        let last = first.checked_add_months(chrono::Months::new(1))?.pred_opt();
        return Some(("card".into(), format!("{named} ending {}", text(card, "/last4")?), last));
    }
    let bank = m.get("us_bank_account")?;
    Some(("bank".into(), format!("Bank account ending {}", text(bank, "/last4")?), None))
}

/// Where that is kept. On AWS the bucket throws it away after some days.
pub fn place(reference: Uuid) -> String {
    format!("payments/begun/{reference}.stripe.json")
}

impl Stripe<'_> {
    async fn post(&self, path: &str, form: &Form, key: String) -> Result<Reply, Answer> {
        send(
            self.http
                .post(format!("{}{path}", self.host))
                .bearer_auth(&self.keys.api_key)
                .header("Stripe-Version", VERSION)
                .header("Idempotency-Key", key)
                .form(form),
        )
        .await
    }
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Reply, Answer> {
        let query: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
        send(self.http.get(format!("{}{path}?{}", self.host, query.join("&"))).bearer_auth(&self.keys.api_key).header("Stripe-Version", VERSION)).await
    }

    /// The account the key belongs to, with live or test, since both can go by one id.
    async fn account(&self, key: &str) -> Option<String> {
        static KNOWN: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());
        let known = |k: &str| KNOWN.lock().ok()?.get(k).cloned();
        if let Some(account) = known(key) {
            return account;
        }
        let reply = self.get("/account", &[]).await.ok()?;
        let mode = self.keys.api_key.split('_').nth(1).unwrap_or_default();
        let account = if reply.status == 200 { text(&reply.body, "/id").map(|id| format!("{id} {mode}")) } else { None };
        if let (200 | 403, Ok(mut known)) = (reply.status, KNOWN.lock()) {
            known.insert(key.into(), account.clone());
        }
        account
    }

    /// Makes sure that money is only ever asked for, and looked for, at one account. Says whether everything that was
    /// ever asked for under this reference was asked there, so that what is not there never happened.
    async fn at_its_account(&self, reference: Uuid, first: bool) -> Result<bool, Answer> {
        let unsure = |_| Answer::refused("Harbor could not write down which Stripe account this is asked at, so it was not sent.");
        let place = place(reference);
        let key = hex::encode(hmac_sha256(self.keys.api_key.as_bytes(), b"harbor"));
        if self.files.get(&place).await.map_err(unsure)?.is_none() {
            let now = AskedAt { key: key.clone(), account: self.account(&key).await, from_the_start: first };
            let bytes = serde_json::to_vec(&now).map_err(|e| unsure(e.into()))?;
            if self.files.put_new(&place, bytes).await.map_err(unsure)? {
                return Ok(first);
            }
        }
        let kept = self.files.get(&place).await.map_err(unsure)?.unwrap_or_default();
        let kept: AskedAt = serde_json::from_slice(&kept).map_err(|e| unsure(e.into()))?;
        if kept.key == key || (kept.account.is_some() && kept.account == self.account(&key).await) {
            return Ok(kept.from_the_start);
        }
        let there = kept.account.as_deref().and_then(|a| a.split(' ').next()).unwrap_or("that is not known");
        Err(Answer::refused(format!("This was asked at the Stripe account {there}, and the key in Harbor may belong to another one. Nothing was asked again.")))
    }

    /// Every item of a list, page after page.
    async fn all(&self, path: &str, query: &[(&str, String)]) -> Result<Vec<Value>, Answer> {
        let mut out: Vec<Value> = Vec::new();
        loop {
            let mut query = query.to_vec();
            query.push(("limit", "100".into()));
            if let Some(last) = out.last().and_then(|v| text(v, "/id")) {
                query.push(("starting_after", last));
            }
            let reply = self.get(path, &query).await?;
            if reply.status != 200 {
                return Err(trouble(&reply));
            }
            let Some(items) = reply.body.get("data").and_then(Value::as_array) else {
                return Err(Answer::Unknown { why: "Stripe's list could not be read.".into() });
            };
            out.extend(items.iter().cloned());
            if items.is_empty() || reply.body.get("has_more").and_then(Value::as_bool) != Some(true) {
                return Ok(out);
            }
        }
    }

    /// Harbor's own payments out of the list, or every refund, for as long as one question may take.
    async fn list_since(&self, s: &Since) -> Result<Answer, Answer> {
        let unread = || Answer::Unknown { why: "Stripe's list of payments could not be read.".into() };
        let begun = std::time::Instant::now();
        let (mut found, mut refunds, mut after) = (Vec::new(), Vec::new(), s.after.clone());
        loop {
            let mut query = vec![("created[gte]", s.since.timestamp().to_string()), ("limit", "100".to_string())];
            query.extend(after.clone().map(|id| ("starting_after", id)));
            if s.refunds {
                query.push(("expand[]", "data.payment_intent".into()));
            }
            let reply = self.get(if s.refunds { "/refunds" } else { "/payment_intents" }, &query).await?;
            if reply.status != 200 {
                return Err(trouble(&reply));
            }
            let items = reply.body.get("data").and_then(Value::as_array).ok_or_else(unread)?;
            for v in items {
                if s.refunds {
                    refunds.extend(listed_refund(v).ok_or_else(unread)?);
                } else {
                    found.extend(listed(v).ok_or_else(unread)?);
                }
            }
            if items.is_empty() || reply.body.get("has_more").and_then(Value::as_bool) != Some(true) {
                return Ok(Answer::Since { found, refunds, next: None });
            }
            after = Some(items.last().and_then(|v| text(v, "/id")).ok_or_else(unread)?);
            if begun.elapsed() > ONE_LOOK || found.len() + refunds.len() >= ONE_PIECE {
                return Ok(Answer::Since { found, refunds, next: after });
            }
        }
    }

    async fn take(&self, c: &Charge) -> Answer {
        or(self.post("/payment_intents", &charge_form(c), c.reference.to_string()).await, |r| read_charge(&r))
    }

    async fn look_for_charge(&self, c: &Charge, sure: bool) -> Answer {
        let mut query = vec![("created[gte]", (c.asked_at - Duration::hours(1)).timestamp().to_string())];
        if let Some(payer) = &c.payer {
            query.push(("customer", payer.clone()));
        }
        or(self.all("/payment_intents", &query).await, |list| {
            let never = || if sure { Answer::Charge(Outcome::Never) } else { not_there() };
            list.iter().find(|v| our(v, "harbor_payment") == Some(c.reference)).map_or_else(never, intent)
        })
    }

    async fn look_for_refund(&self, r: &Refund, sure: bool) -> Answer {
        or(self.all("/refunds", &[("payment_intent", r.payment_ref.clone())]).await, |list| {
            let never = || if sure { Answer::Refund(RefundOutcome::Never) } else { not_there() };
            list.iter().find(|v| our(v, "harbor_refund") == Some(r.reference)).map_or_else(never, refund_outcome)
        })
    }

    async fn give_back(&self, r: &Refund) -> Answer {
        or(self.post("/refunds", &refund_form(r), r.reference.to_string()).await, |r| read_refund(&r))
    }

    async fn find_payouts(&self, since: NaiveDate, until: NaiveDate) -> Result<Vec<Payout>, Answer> {
        let at = |d: NaiveDate| d.and_time(chrono::NaiveTime::MIN).and_utc().timestamp().to_string();
        let query = [("status", "paid".to_string()), ("arrival_date[gte]", at(since)), ("arrival_date[lte]", at(until))];
        let mut payouts = Vec::new();
        for p in self.all("/payouts", &query).await? {
            let unread = || Answer::Unknown { why: "A payout from Stripe could not be read.".into() };
            let provider_ref = text(&p, "/id").ok_or_else(unread)?;
            let lines = self.all("/balance_transactions", &[("payout", provider_ref.clone()), ("expand[]", "data.source".into())]).await?;
            payouts.push(Payout {
                arrived_on: day(&p, "/arrival_date").ok_or_else(unread)?,
                net_minor: p.get("amount").and_then(Value::as_i64).ok_or_else(unread)?,
                currency: text(&p, "/currency").ok_or_else(unread)?.to_uppercase(),
                lines: lines.iter().filter_map(payout_line).collect(),
                provider_ref,
            });
        }
        Ok(payouts)
    }

    /// A finished page says only that something was stored. What it was is asked for.
    async fn stored(&self, session: &Value) -> Result<About, Answer> {
        let (Some(reference), Some(setup)) = (text(session, "/client_reference_id").and_then(|t| t.parse().ok()), text(session, "/setup_intent")) else {
            return Ok(About::Other);
        };
        let reply = self.get(&format!("/setup_intents/{setup}"), &[("expand[]", "payment_method".into())]).await?;
        if reply.status != 200 {
            return Err(trouble(&reply));
        }
        let method = reply.body.get("payment_method").unwrap_or(&Value::Null);
        let (Some(token), Some((kind, label, expires_on))) = (text(method, "/id"), method_label(method)) else {
            return Err(Answer::Unknown { why: "The way to pay that was stored could not be read.".into() });
        };
        Ok(About::Stored {
            reference,
            token,
            payer: text(session, "/customer"),
            kind,
            label,
            expires_on,
            same_account: text(method, "/us_bank_account/fingerprint"),
        })
    }

    /// The bank reports a payment as fraud, often before anybody disputes it.
    async fn reported(&self, object: &Value) -> Result<About, Answer> {
        let mut payment = text(object, "/payment_intent");
        if let (None, Some(charge)) = (&payment, text(object, "/charge")) {
            let reply = self.get(&format!("/charges/{charge}"), &[]).await?;
            if reply.status != 200 {
                return Err(trouble(&reply));
            }
            payment = text(&reply.body, "/payment_intent");
        }
        let Some(payment_ref) = payment else { return Ok(About::Unknown) };
        Ok(About::Warned { payment_ref, kind: "fraud_report".into(), code: text(object, "/fraud_type"), answer_by: None })
    }

    /// What news in the list is about. The list shows it as the version of Stripe's API wrote it that the account had then,
    /// so the thing itself is asked for again.
    async fn about_now(&self, kind: &str, was: &Value) -> Result<About, Answer> {
        let of = match kind.split('.').next() {
            Some("refund") => "refunds",
            Some("charge") => "disputes",
            Some("radar") => "radar/early_fraud_warnings",
            Some("checkout") if text(was, "/mode").as_deref() == Some("setup") => "checkout/sessions",
            Some("payment_method") if kind != "payment_method.detached" => "payment_methods",
            _ => return self.about(kind, was).await,
        };
        let Some(id) = text(was, "/id") else { return Ok(About::Unknown) };
        let reply = self.get(&format!("/{of}/{id}"), &[]).await?;
        match reply.status {
            200 => self.about(kind, &reply.body).await,
            404 => self.about(kind, was).await,
            _ => Err(trouble(&reply)),
        }
    }

    /// Disputes and fraud reports as they stand, whether or not there was news of them.
    async fn listed(&self, lists: &Lists) -> Result<Vec<Notice>, Answer> {
        let since = [("created[gte]", lists.since.timestamp().to_string())];
        let mut found: Vec<(&str, Value)> = self.all("/disputes", &since).await?.into_iter().map(|v| ("charge.dispute.updated", v)).collect();
        for id in &lists.open {
            if found.iter().any(|(_, v)| text(v, "/id").as_deref() == Some(id)) {
                continue;
            }
            let reply = self.get(&format!("/disputes/{id}"), &[]).await?;
            match reply.status {
                200 => found.push(("charge.dispute.updated", reply.body)),
                404 => {}
                _ => return Err(trouble(&reply)),
            }
        }
        found.extend(self.all("/radar/early_fraud_warnings", &since).await?.into_iter().map(|v| ("radar.early_fraud_warning.created", v)));
        let mut news = Vec::new();
        for (kind, v) in found {
            let Some(id) = text(&v, "/id") else { continue };
            // Heard once for each state it is in.
            let id = format!("{BY_LOOKING}{id}:{}", text(&v, "/status").unwrap_or_default());
            news.push(Notice { id, kind: kind.into(), about: self.about(kind, &v).await?, seen: Default::default() });
        }
        Ok(news)
    }

    async fn about(&self, kind: &str, object: &Value) -> Result<About, Answer> {
        Ok(match kind {
            "payment_intent.succeeded" | "payment_intent.payment_failed" | "payment_intent.processing" | "payment_intent.canceled" => {
                match (intent(object), text(object, "/id")) {
                    (Answer::Charge(outcome), Some(provider_ref)) => About::Charge { reference: our(object, "harbor_payment"), provider_ref, outcome },
                    _ => About::Unknown,
                }
            }
            "refund.created" | "refund.updated" | "refund.failed" => match (refund_outcome(object), text(object, "/id")) {
                (Answer::Refund(outcome), Some(provider_ref)) => About::Refund { reference: our(object, "harbor_refund"), provider_ref, outcome },
                _ => About::Unknown,
            },
            "charge.dispute.created" | "charge.dispute.updated" | "charge.dispute.closed" => dispute(object),
            "checkout.session.completed" if text(object, "/mode").as_deref() == Some("setup") => self.stored(object).await?,
            "radar.early_fraud_warning.created" => self.reported(object).await?,
            "payment_method.automatically_updated" | "payment_method.updated" => renewed(object),
            "payment_method.detached" => text(object, "/id").map_or(About::Unknown, |token| About::Gone { token, payer: None }),
            "payout.paid" => About::PayoutReady,
            // Each of these comes beside one that Harbor reads, or moves no money.
            "charge.succeeded"
            | "charge.pending"
            | "charge.failed"
            | "charge.captured"
            | "charge.updated"
            | "charge.refunded"
            | "charge.refund.updated"
            | "charge.dispute.funds_withdrawn"
            | "charge.dispute.funds_reinstated"
            | "radar.early_fraud_warning.updated"
            | "payment_method.attached"
            | "payment_intent.created"
            | "payment_intent.requires_action"
            | "payout.created"
            | "payout.updated"
            | "payout.reconciliation_completed"
            | "balance.available" => About::Other,
            _ if ["checkout.session.", "setup_intent.", "customer."].iter().any(|k| kind.starts_with(k)) => About::Other,
            _ => About::Unknown,
        })
    }
}

/// The words of an answer that is not the one that was asked for.
fn why(answer: Answer) -> String {
    match answer {
        Answer::Refused { why, .. } | Answer::Unknown { why } | Answer::Charge(Outcome::Declined { text: why, .. }) => why,
        _ => "Stripe's answer could not be read.".into(),
    }
}

fn renewed(method: &Value) -> About {
    match (text(method, "/id"), method_label(method)) {
        (Some(token), Some((_, label, expires_on))) => {
            let last_four = text(method, "/card/last4").or_else(|| text(method, "/us_bank_account/last4"));
            About::Renewed { token, label: Some(label), last_four, expires_on }
        }
        _ => About::Unknown,
    }
}

fn dispute(object: &Value) -> About {
    let Some(payment_ref) = text(object, "/payment_intent") else { return About::Unknown };
    // Stripe writes 0 when the bank takes no answer.
    let answer_by = object.pointer("/evidence_details/due_by").and_then(Value::as_i64).filter(|t| *t > 0).and_then(|t| DateTime::from_timestamp(t, 0));
    let code = text(object, "/reason");
    let state = match text(object, "/status").as_deref() {
        Some("won" | "warning_closed" | "prevented") => "won",
        Some("lost") => "lost",
        // A warning takes no money yet.
        Some("warning_needs_response" | "warning_under_review") => return About::Warned { payment_ref, kind: "inquiry".into(), code, answer_by },
        Some("under_review") => "answered",
        _ => "open",
    };
    match (text(object, "/id"), object.get("amount").and_then(Value::as_i64)) {
        (Some(provider_ref), Some(amount_minor)) => {
            About::Dispute { payment_ref, provider_ref, amount_minor, state: state.into(), reason: code.as_ref().map(|r| r.replace('_', " ")), code, answer_by }
        }
        _ => About::Unknown,
    }
}

/// Not in the list of an account, when it is not certain that it was only ever asked for there.
fn not_there() -> Answer {
    Answer::Unknown { why: "It is not at the Stripe account Harbor has a key for, and Harbor cannot show that it was asked for nowhere else.".into() }
}

fn or<T>(result: Result<T, Answer>, then: impl FnOnce(T) -> Answer) -> Answer {
    match result {
        Ok(v) => then(v),
        Err(answer) => answer,
    }
}

impl Provider for Stripe<'_> {
    async fn charge(&self, c: &Charge) -> Answer {
        match self.at_its_account(c.reference, true).await {
            Ok(_) => self.take(c).await,
            Err(answer) => answer,
        }
    }

    async fn charge_state(&self, c: &Charge) -> Answer {
        let sure = match self.at_its_account(c.reference, false).await {
            Ok(sure) => sure,
            Err(answer) => return answer,
        };
        if Utc::now() - c.asked_at < KEY_LASTS {
            // The same key gives the first answer again, or charges now if the first never arrived.
            return self.take(c).await;
        }
        self.look_for_charge(c, sure).await
    }

    async fn find_charge(&self, c: &Charge) -> Answer {
        match self.at_its_account(c.reference, false).await {
            Ok(sure) => self.look_for_charge(c, sure).await,
            Err(answer) => answer,
        }
    }

    async fn refund(&self, r: &Refund) -> Answer {
        match self.at_its_account(r.reference, true).await {
            Ok(_) => self.give_back(r).await,
            Err(answer) => answer,
        }
    }

    async fn refund_state(&self, r: &Refund) -> Answer {
        let sure = match self.at_its_account(r.reference, false).await {
            Ok(sure) => sure,
            Err(answer) => return answer,
        };
        if Utc::now() - r.asked_at < KEY_LASTS {
            return self.give_back(r).await;
        }
        self.look_for_refund(r, sure).await
    }

    async fn find_refund(&self, r: &Refund) -> Answer {
        match self.at_its_account(r.reference, false).await {
            Ok(sure) => self.look_for_refund(r, sure).await,
            Err(answer) => answer,
        }
    }

    async fn store_page(&self, p: &StorePage) -> Answer {
        or(self.post("/checkout/sessions", &page_form(p), p.reference.to_string()).await, page)
    }

    async fn pay_page(&self, p: &PayPage) -> Answer {
        or(self.post("/checkout/sessions", &pay_form(p), p.reference.to_string()).await, page)
    }

    async fn pay_page_state(&self, p: &PayPage) -> Answer {
        let Some(page) = &p.page_ref else { return Answer::Unknown { why: "Stripe has not named the page yet.".into() } };
        or(self.get(&format!("/checkout/sessions/{page}"), &[("expand[]", "payment_intent".into())]).await, |r| {
            if r.status == 200 { page_now(&r.body) } else { trouble(&r) }
        })
    }

    /// What Stripe answers to the closing is not relied on. Only asking afterwards says how the page stands.
    async fn pay_page_close(&self, p: &PayPage) -> Answer {
        if let Some(page) = &p.page_ref {
            let _ = self.post(&format!("/checkout/sessions/{page}/expire"), &Vec::new(), format!("close-{}", Uuid::now_v7())).await;
        }
        self.pay_page_state(p).await
    }

    async fn payouts(&self, since: NaiveDate, until: NaiveDate) -> Answer {
        or(self.find_payouts(since, until).await, Answer::Payouts)
    }

    async fn since(&self, s: &Since) -> Answer {
        self.list_since(s).await.unwrap_or_else(|no| no)
    }

    async fn missed(&self, m: &Missed) -> Answer {
        let begun = std::time::Instant::now();
        let (mut news, mut more, mut failed) = (Vec::new(), false, None);
        let mut query = vec![("created[gte]", m.since.timestamp().to_string())];
        query.extend(LOOKED_FOR.iter().map(|kind| ("types[]", (*kind).to_string())));
        match self.all("/events", &query).await {
            // The newest stands first, and what came first is read first.
            Ok(events) => {
                for v in events.iter().rev() {
                    let (Some(id), Some(kind)) = (text(v, "/id"), text(v, "/type")) else { continue };
                    if m.known.contains(&id) {
                        continue;
                    }
                    if begun.elapsed() > ONE_LOOK {
                        more = true;
                        break;
                    }
                    match self.about_now(&kind, v.pointer("/data/object").unwrap_or(&Value::Null)).await {
                        Ok(about) => news.push(Notice { id, kind, about, seen: Default::default() }),
                        // The others are still read, and this one is again the next time.
                        Err(e) => failed = failed.or(Some(why(e))),
                    }
                }
            }
            Err(e) => failed = Some(why(e)),
        }
        match &m.lists {
            Some(_) if more => {}
            Some(lists) => match self.listed(lists).await {
                Ok(found) => news.extend(found),
                Err(e) => failed = failed.or(Some(why(e))),
            },
            None => {}
        }
        Answer::Missed { news, more, failed }
    }

    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer {
        let header = headers.get("stripe-signature").map(String::as_str).unwrap_or_default();
        if !signed(header, body, &self.keys.notice_secret, self.came_at) {
            return Answer::refused("The signature is not right.");
        }
        let Ok(v) = serde_json::from_slice::<Value>(body) else { return Answer::refused("The notice could not be read.") };
        let (Some(id), Some(kind)) = (text(&v, "/id"), text(&v, "/type")) else { return Answer::refused("The notice has no id.") };
        or(self.about(&kind, v.pointer("/data/object").unwrap_or(&Value::Null)).await, |about| {
            Answer::Notices(vec![Notice { id, kind, about, seen: Default::default() }])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn a_page_to_pay_on_names_the_payment_in_what_it_takes() {
        let opened_at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let reference = Uuid::from_u128(7);
        let page = PayPage {
            reference,
            amount_minor: 12_900,
            currency: "USD".into(),
            country: "US".into(),
            kind: "bank".into(),
            return_url: "https://harbor.example.com/pay".into(),
            opened_at,
            page_ref: None,
        };
        let form: HashMap<_, _> = pay_form(&page).into_iter().collect();
        assert_eq!(form["payment_intent_data[metadata][harbor_payment]"], reference.to_string());
        assert_eq!(form["line_items[0][price_data][unit_amount]"], "12900");
        assert_eq!(form["payment_method_types[0]"], "us_bank_account");
        assert_eq!(form["expires_at"], "1800086400");
    }

    #[test]
    fn a_page_is_only_closed_when_nothing_can_come_of_it() {
        let now = |status: &str, intent: Value| match page_now(&json!({ "status": status, "payment_intent": intent })) {
            Answer::PageNow(now) => Some(now),
            _ => None,
        };
        let intent = |status: &str| json!({ "id": "pi_1", "status": status });
        assert_eq!(now("open", Value::Null), Some(PageNow::Open));
        assert_eq!(now("open", intent("requires_payment_method")), Some(PageNow::Open));
        assert_eq!(now("expired", Value::Null), Some(PageNow::Ended));
        assert_eq!(now("expired", intent("canceled")), Some(PageNow::Ended));
        assert_eq!(now("expired", intent("requires_action")), Some(PageNow::Closed), "they can still confirm it");
        assert_eq!(now("expired", intent("requires_payment_method")), Some(PageNow::Closed));
        assert_eq!(now("expired", json!("pi_1")), Some(PageNow::Closed), "it does not say how the payment stands");
        assert_eq!(now("expired", intent("processing")), Some(PageNow::Paying));
        assert_eq!(now("complete", intent("processing")), Some(PageNow::Paying));
        assert_eq!(now("complete", intent("requires_action")), Some(PageNow::Paying));
        assert_eq!(now("complete", intent("requires_payment_method")), Some(PageNow::Closed));
        assert_eq!(now("complete", Value::Null), Some(PageNow::Done));
        assert_eq!(now("something new", Value::Null), None);
        let paid = json!({ "id": "pi_1", "status": "succeeded", "amount_received": 12_900, "currency": "usd" });
        assert!(matches!(page_now(&json!({ "status": "complete", "payment_intent": paid })), Answer::Charge(Outcome::Paid { .. })));
    }

    fn charge() -> Charge {
        Charge {
            reference: Uuid::nil(),
            token: "pm_1".into(),
            payer: Some("cus_1".into()),
            amount_minor: 12_900,
            currency: "USD".into(),
            kind: "card".into(),
            asked_at: Utc::now(),
            scheduled: true,
        }
    }

    #[test]
    fn a_charge_is_asked_for_as_the_documentation_says() {
        let form: HashMap<_, _> = charge_form(&charge()).into_iter().collect();
        for (k, v) in
            [("amount", "12900"), ("currency", "usd"), ("customer", "cus_1"), ("payment_method", "pm_1"), ("off_session", "true"), ("confirm", "true")]
        {
            assert_eq!(form[k], v, "{k}");
        }
        assert_eq!(form["metadata[harbor_payment]"], Uuid::nil().to_string());
    }

    #[test]
    fn only_a_clear_no_is_a_no() {
        let reply = |status, body| read_charge(&Reply { status, body, retry: false });
        let paid = reply(200, json!({ "id": "pi_1", "status": "succeeded", "amount_received": 12_900, "currency": "usd" }));
        assert_eq!(paid, Answer::Charge(Outcome::Paid { provider_ref: "pi_1".into(), amount_minor: 12_900, currency: "USD".into() }));
        let no = reply(
            402,
            json!({ "error": { "code": "card_declined", "decline_code": "insufficient_funds", "message": "Your card has insufficient funds.", "payment_intent": { "id": "pi_2" } } }),
        );
        assert!(matches!(no, Answer::Charge(Outcome::Declined { code, provider_ref: Some(r), .. }) if r == "pi_2" && code == "insufficient_funds"));
        let lost = reply(402, json!({ "error": { "code": "card_declined", "decline_code": "lost_card" } }));
        assert!(matches!(lost, Answer::Charge(Outcome::Declined { code, .. }) if code == "lost_card"));
        assert!(matches!(reply(200, json!({ "id": "pi_3", "status": "processing" })), Answer::Charge(Outcome::Pending { .. })));
        // A clash of keys, a limit or a failure over there says nothing about the money.
        for status in [409, 429, 500, 502] {
            assert!(matches!(reply(status, json!({ "error": { "message": "x" } })), Answer::Unknown { .. }), "{status}");
        }
        assert!(matches!(reply(200, Value::Null), Answer::Unknown { .. }));
        assert!(matches!(reply(401, json!({ "error": { "message": "Invalid API Key" } })), Answer::Refused { .. }));
    }

    #[test]
    fn a_refusal_says_whom_it_is_about() {
        let about = |status, error: Value| match read_charge(&Reply { status, body: json!({ "error": error }), retry: false }) {
            Answer::Refused { about, .. } => Some(about),
            _ => None,
        };
        for (status, error) in [
            (401, json!({ "message": "Invalid API Key provided" })),
            (403, json!({ "message": "The provided key does not have the required permissions" })),
            (400, json!({ "code": "account_invalid" })),
        ] {
            assert_eq!(about(status, error.clone()), Some(Whom::Club), "{error}");
        }
        for param in ["payment_method", "customer"] {
            assert_eq!(about(400, json!({ "code": "resource_missing", "param": param })), Some(Whom::Payer));
        }
        for error in
            [json!({ "code": "resource_missing", "param": "mandate" }), json!({ "code": "livemode_mismatch" }), json!({ "code": "from next year" }), json!({})]
        {
            assert_eq!(about(400, error.clone()), Some(Whom::Odd), "{error}");
        }
        for code in ["payment_method_unactivated", "capability_not_active", "sepa_unsupported_account"] {
            assert_eq!(about(400, json!({ "code": code, "param": "payment_method" })), Some(Whom::Kind), "{code}");
        }
        // The same key again, whatever it is refused with.
        assert_eq!(about(401, json!({ "type": "idempotency_error" })), None);
        assert_eq!(about(403, json!({ "code": "idempotency_key_in_use" })), None);
    }

    #[test]
    fn a_key_stripe_knows_already_is_never_a_no() {
        for (status, error) in [
            (400, json!({ "type": "idempotency_error", "message": "Keys for idempotent requests can only be used with the same parameters." })),
            (402, json!({ "type": "idempotency_error" })),
            (400, json!({ "type": "invalid_request_error", "code": "idempotency_key_in_use" })),
            (409, json!({ "type": "invalid_request_error", "code": "idempotency_key_in_use" })),
        ] {
            let reply = || Reply { status, body: json!({ "error": error }), retry: false };
            for (what, answer) in [("charge", read_charge(&reply())), ("refund", read_refund(&reply())), ("page", page(reply()))] {
                assert!(matches!(answer, Answer::Unknown { .. }), "{what} {status} {error}: {answer:?}");
            }
        }
        let other = || Reply { status: 400, body: json!({ "error": { "type": "invalid_request_error", "message": "x" } }), retry: false };
        assert!(matches!(read_charge(&other()), Answer::Refused { .. }));
        assert!(matches!(read_refund(&other()), Answer::Refund(RefundOutcome::Failed { provider_ref: None, .. })));
        assert!(matches!(page(other()), Answer::Refused { .. }));
    }

    #[test]
    fn a_signature_is_checked_with_its_time() {
        let body = br#"{"id":"evt_1"}"#;
        let good = hex::encode(hmac_sha256(b"whsec_x", b"1700000000.{\"id\":\"evt_1\"}"));
        let header = format!("t=1700000000,v1=00ff,v1={good},v0=zz,destination=we_1");
        assert!(signed(&header, body, "whsec_x", 1_700_000_100));
        assert!(!signed(&header, body, "whsec_y", 1_700_000_100));
        assert!(!signed(&header, br#"{"id":"evt_2"}"#, "whsec_x", 1_700_000_100));
        assert!(!signed(&header, body, "whsec_x", 1_700_000_400));
        assert!(!signed(&header, body, "", 1_700_000_100));
        assert!(!signed("", body, "whsec_x", 1_700_000_100));
    }

    #[tokio::test]
    async fn a_dispute_says_until_when_it_can_be_answered() {
        let files = Files::Folder(std::env::temp_dir());
        let stripe = Stripe { keys: Keys::default(), http: reqwest::Client::new(), host: HOST.into(), files: &files, came_at: 0 };
        let object = |status: &str, due_by: Value| json!({ "id": "du_1", "payment_intent": "pi_1", "amount": 1000, "reason": "general", "status": status, "evidence_details": { "due_by": due_by, "submission_count": 0 } });
        for kind in ["charge.dispute.created", "charge.dispute.updated", "charge.dispute.closed"] {
            for (due_by, day) in [(json!(1_682_294_399), DateTime::from_timestamp(1_682_294_399, 0)), (json!(0), None), (Value::Null, None)] {
                let heard = stripe.about(kind, &object("needs_response", due_by.clone())).await.unwrap();
                assert!(matches!(&heard, About::Dispute { state, answer_by, .. } if state == "open" && *answer_by == day), "{kind} {due_by}: {heard:?}");
                let answered = stripe.about(kind, &object("under_review", due_by.clone())).await.unwrap();
                assert!(matches!(&answered, About::Dispute { state, amount_minor: 1000, .. } if state == "answered"), "{kind} {due_by}: {answered:?}");
                let asked = stripe.about(kind, &object("warning_needs_response", due_by.clone())).await.unwrap();
                assert!(matches!(&asked, About::Warned { answer_by, .. } if *answer_by == day), "{kind} {due_by}: {asked:?}");
            }
        }
    }

    /// The guide names the same events as the settings page, and Harbor reads each of them.
    #[tokio::test]
    async fn the_guide_names_every_event_that_is_read() {
        let guide = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/payments/stripe.md")).unwrap();
        let files = Files::Folder(std::env::temp_dir());
        let stripe = Stripe { keys: Keys::default(), http: reqwest::Client::new(), host: HOST.into(), files: &files, came_at: 0 };
        for kind in EVENTS {
            assert!(guide.contains(&format!("`{kind}`")), "{kind}");
            let setup = json!({ "mode": "setup" });
            if *kind != "checkout.session.completed" {
                assert_ne!(stripe.about(kind, &setup).await.unwrap(), About::Other, "{kind}");
            }
        }
    }

    #[tokio::test]
    async fn what_becomes_of_a_card_is_read() {
        let files = Files::Folder(std::env::temp_dir());
        let stripe = Stripe { keys: Keys::default(), http: reqwest::Client::new(), host: HOST.into(), files: &files, came_at: 0 };
        let card = json!({ "id": "pm_1", "customer": null, "card": { "brand": "visa", "last4": "7777", "exp_month": 12, "exp_year": 2039 } });
        for kind in ["payment_method.automatically_updated", "payment_method.updated"] {
            let About::Renewed { token, label, last_four, expires_on } = stripe.about(kind, &card).await.unwrap() else { panic!("{kind}") };
            assert_eq!((token.as_str(), label.as_deref(), last_four.as_deref()), ("pm_1", Some("Visa ending 7777"), Some("7777")));
            assert_eq!(expires_on, NaiveDate::from_ymd_opt(2039, 12, 31));
        }
        assert_eq!(stripe.about("payment_method.detached", &card).await.unwrap(), About::Gone { token: "pm_1".into(), payer: None });
        let report = json!({ "id": "issfr_1", "charge": "ch_1", "payment_intent": "pi_1", "fraud_type": "made_with_stolen_card" });
        let heard = stripe.about("radar.early_fraud_warning.created", &report).await.unwrap();
        assert!(matches!(&heard, About::Warned { payment_ref, kind, .. } if payment_ref == "pi_1" && kind == "fraud_report"), "{heard:?}");
        assert_eq!(stripe.about("radar.early_fraud_warning.updated", &report).await.unwrap(), About::Other);
    }

    #[test]
    fn a_payout_line_names_the_payment_it_is_for() {
        let line = payout_line(
            &json!({ "id": "txn_1", "type": "charge", "amount": 12_900, "fee": 404, "source": { "id": "ch_1", "object": "charge", "payment_intent": "pi_1" } }),
        )
        .unwrap();
        assert_eq!((line.kind.as_str(), line.provider_ref.as_deref(), line.gross_minor, line.fee_minor), ("payment", Some("pi_1"), 12_900, 404));
        assert_eq!(payout_line(&json!({ "id": "txn_2", "type": "payout", "amount": -1, "fee": 0 })), None);
    }

    proptest! {
        #[test]
        fn nothing_forged_gets_through(header in ".{0,120}", body in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert!(!signed(&header, &body, "whsec_x", 1_700_000_000));
        }
    }
}
