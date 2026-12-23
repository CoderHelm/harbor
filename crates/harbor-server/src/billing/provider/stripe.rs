//! Stripe, written against its public documentation for the API version below.
//! It has not been tried with a real account.

use std::collections::HashMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{
    About, Answer, Charge, Keys, Notice, Outcome, PageNow, PayPage, Payout, PayoutLine, Provider, Refund, RefundOutcome, Reply, StorePage, hmac_sha256, same,
    send, text,
};

const VERSION: &str = "2026-12-16.endive";
const HOST: &str = "https://api.stripe.com/v1";
/// Stripe forgets a key after 24 hours. Before that, asking again is always safe.
const KEY_LASTS: Duration = Duration::hours(23);
/// How old a signed notice may be.
const TOLERANCE: i64 = 300;

pub struct Stripe {
    pub keys: Keys,
    pub http: reqwest::Client,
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
    let mut form = vec![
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
    ];
    if let Some(keep) = &p.keep {
        form.push(("payment_intent_data[setup_future_usage]", "off_session".into()));
        form.push(("metadata[harbor_keep]", "card".into()));
        form.push(customer(keep.payer.as_ref()));
    }
    form
}

fn customer(known: Option<&String>) -> (&'static str, String) {
    known.map_or_else(|| ("customer_creation", "always".into()), |c| ("customer", c.clone()))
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
    form.push(customer(p.payer.as_ref()));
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
fn page_now(session: &Value) -> Answer {
    match (text(session, "/status").as_deref(), session.get("payment_intent").filter(|v| v.is_object()).map(intent)) {
        (_, Some(Answer::Charge(paid @ Outcome::Paid { .. }))) => Answer::Charge(paid),
        (_, Some(Answer::Charge(Outcome::Pending { .. }))) => Answer::PageNow(PageNow::Paying),
        (Some("open"), _) => Answer::PageNow(PageNow::Open),
        (Some("expired"), _) => Answer::PageNow(PageNow::Closed),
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

/// A reply that is not a yes. Only one that says nothing was done may be taken as a no.
fn trouble(reply: &Reply) -> Answer {
    let error = reply.body.get("error").unwrap_or(&Value::Null);
    let message = text(error, "/message").unwrap_or_else(|| format!("Stripe answered {}.", reply.status));
    match reply.status {
        402 => Answer::Charge(declined(error, text(error, "/payment_intent/id"))),
        400 | 401 | 403 | 404 => Answer::Refused { why: message },
        _ => Answer::Unknown { why: message },
    }
}

fn read_charge(reply: &Reply) -> Answer {
    if reply.status == 200 { intent(&reply.body) } else { trouble(reply) }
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
        Answer::Charge(_) => Answer::Refused { why: "Stripe refused the refund.".into() },
        // Stripe answers 400 when a refund is more than what is left, and nothing was given back.
        Answer::Refused { why } if reply.status == 400 => Answer::Refund(RefundOutcome::Failed { provider_ref: None, why }),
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

/// The card a payment was made with, if Stripe stored it for later.
fn kept_card(payment: &Value, payer: Option<String>) -> About {
    let method = payment.get("payment_method").unwrap_or(&Value::Null);
    let later = text(payment, "/setup_future_usage").as_deref() == Some("off_session") && text(payment, "/status").as_deref() == Some("succeeded");
    match (text(payment, "/id"), text(method, "/id"), method_label(method)) {
        (Some(payment_ref), Some(token), Some((kind, label, expires_on))) if later && kind == "card" => {
            About::Kept { payment_ref, token, payer: payer.or_else(|| text(payment, "/customer")), label, expires_on }
        }
        _ => About::Other,
    }
}

impl Stripe {
    async fn post(&self, path: &str, form: &Form, key: String) -> Result<Reply, Answer> {
        send(
            self.http.post(format!("{HOST}{path}")).bearer_auth(&self.keys.api_key).header("Stripe-Version", VERSION).header("Idempotency-Key", key).form(form),
        )
        .await
    }
    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Reply, Answer> {
        let query: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
        send(self.http.get(format!("{HOST}{path}?{}", query.join("&"))).bearer_auth(&self.keys.api_key).header("Stripe-Version", VERSION)).await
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

    /// The same for a page that took a payment and stored the card with it.
    async fn kept(&self, session: &Value) -> Result<About, Answer> {
        let Some(payment) = text(session, "/payment_intent") else { return Ok(About::Other) };
        let reply = self.get(&format!("/payment_intents/{payment}"), &[("expand[]", "payment_method".into())]).await?;
        if reply.status != 200 {
            return Err(trouble(&reply));
        }
        Ok(kept_card(&reply.body, text(session, "/customer")))
    }

    async fn about(&self, kind: &str, object: &Value) -> Result<About, Answer> {
        Ok(match kind {
            "payment_intent.succeeded" | "payment_intent.payment_failed" | "payment_intent.processing" | "payment_intent.canceled" => {
                match (intent(object), text(object, "/id")) {
                    (Answer::Charge(outcome), Some(provider_ref)) => About::Charge { reference: our(object, "harbor_payment"), provider_ref, outcome },
                    _ => About::Other,
                }
            }
            "refund.created" | "refund.updated" | "refund.failed" => match (refund_outcome(object), text(object, "/id")) {
                (Answer::Refund(outcome), Some(provider_ref)) => About::Refund { reference: our(object, "harbor_refund"), provider_ref, outcome },
                _ => About::Other,
            },
            "charge.dispute.created" | "charge.dispute.closed" => {
                let state = match text(object, "/status").as_deref() {
                    Some("won" | "warning_closed" | "prevented") => "won",
                    Some("lost") => "lost",
                    // A warning takes no money yet.
                    Some("warning_needs_response" | "warning_under_review") => {
                        let answer_by = object.pointer("/evidence_details/due_by").and_then(Value::as_i64).and_then(|t| chrono::DateTime::from_timestamp(t, 0));
                        return Ok(text(object, "/payment_intent").map_or(About::Other, |payment_ref| About::Warned {
                            payment_ref,
                            kind: "inquiry".into(),
                            code: text(object, "/reason"),
                            answer_by,
                        }));
                    }
                    _ => "open",
                };
                match (text(object, "/payment_intent"), text(object, "/id"), object.get("amount").and_then(Value::as_i64)) {
                    (Some(payment_ref), Some(provider_ref), Some(amount_minor)) => About::Dispute {
                        payment_ref,
                        provider_ref,
                        amount_minor,
                        state: state.into(),
                        reason: text(object, "/reason").map(|r| r.replace('_', " ")),
                        code: text(object, "/reason"),
                    },
                    _ => About::Other,
                }
            }
            "checkout.session.completed" if text(object, "/mode").as_deref() == Some("setup") => self.stored(object).await?,
            "checkout.session.completed" if text(object, "/metadata/harbor_keep").is_some() => self.kept(object).await?,
            "payout.paid" => About::PayoutReady,
            _ => About::Other,
        })
    }
}

fn or<T>(result: Result<T, Answer>, then: impl FnOnce(T) -> Answer) -> Answer {
    match result {
        Ok(v) => then(v),
        Err(answer) => answer,
    }
}

impl Provider for Stripe {
    async fn charge(&self, c: &Charge) -> Answer {
        or(self.post("/payment_intents", &charge_form(c), c.reference.to_string()).await, |r| read_charge(&r))
    }

    async fn charge_state(&self, c: &Charge) -> Answer {
        if Utc::now() - c.asked_at < KEY_LASTS {
            // The same key gives the first answer again, or charges now if the first never arrived.
            return self.charge(c).await;
        }
        let mut query = vec![("created[gte]", (c.asked_at - Duration::hours(1)).timestamp().to_string())];
        if let Some(payer) = &c.payer {
            query.push(("customer", payer.clone()));
        }
        or(self.all("/payment_intents", &query).await, |list| {
            list.iter().find(|v| our(v, "harbor_payment") == Some(c.reference)).map_or(Answer::Charge(Outcome::Never), intent)
        })
    }

    async fn refund(&self, r: &Refund) -> Answer {
        or(self.post("/refunds", &refund_form(r), r.reference.to_string()).await, |r| read_refund(&r))
    }

    async fn refund_state(&self, r: &Refund) -> Answer {
        if Utc::now() - r.asked_at < KEY_LASTS {
            return self.refund(r).await;
        }
        or(self.all("/refunds", &[("payment_intent", r.payment_ref.clone())]).await, |list| {
            list.iter().find(|v| our(v, "harbor_refund") == Some(r.reference)).map_or(Answer::Refund(RefundOutcome::Never), refund_outcome)
        })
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

    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer {
        let header = headers.get("stripe-signature").map(String::as_str).unwrap_or_default();
        if !signed(header, body, &self.keys.notice_secret, Utc::now().timestamp()) {
            return Answer::Refused { why: "The signature is not right.".into() };
        }
        let Ok(v) = serde_json::from_slice::<Value>(body) else { return Answer::Refused { why: "The notice could not be read.".into() } };
        let (Some(id), Some(kind)) = (text(&v, "/id"), text(&v, "/type")) else { return Answer::Refused { why: "The notice has no id.".into() } };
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
            keep: None,
        };
        let form: HashMap<_, _> = pay_form(&page).into_iter().collect();
        assert!(!form.contains_key("payment_intent_data[setup_future_usage]") && !form.contains_key("customer_creation"));
        assert_eq!(form["payment_intent_data[metadata][harbor_payment]"], reference.to_string());
        assert_eq!(form["line_items[0][price_data][unit_amount]"], "12900");
        assert_eq!(form["payment_method_types[0]"], "us_bank_account");
        assert_eq!(form["expires_at"], "1800086400");
        for (payer, field) in [(None, ("customer_creation", "always")), (Some("cus_1".to_string()), ("customer", "cus_1"))] {
            let keep = Some(crate::billing::provider::KeepFor { payer, account: Uuid::from_u128(8) });
            let form: HashMap<_, _> = pay_form(&PayPage { kind: "card".into(), keep, ..page.clone() }).into_iter().collect();
            assert_eq!((form["payment_intent_data[setup_future_usage]"].as_str(), form[field.0].as_str()), ("off_session", field.1));
            assert_eq!((form["metadata[harbor_keep]"].as_str(), form["mode"].as_str()), ("card", "payment"));
        }
    }

    #[test]
    fn only_a_card_that_was_paid_with_and_stored_for_later_is_kept() {
        let method = json!({ "id": "pm_1", "card": { "brand": "visa", "last4": "4242", "exp_month": 1, "exp_year": 2030 } });
        let payment = |status: &str, usage: Value, method: &Value| json!({ "id": "pi_1", "status": status, "setup_future_usage": usage, "payment_method": method, "customer": "cus_1" });
        let kept = kept_card(&payment("succeeded", json!("off_session"), &method), None);
        let About::Kept { payment_ref, token, payer, label, expires_on } = kept else { panic!("{kept:?}") };
        assert_eq!((payment_ref.as_str(), token.as_str(), payer.as_deref(), label.as_str()), ("pi_1", "pm_1", Some("cus_1"), "Visa ending 4242"));
        assert_eq!(expires_on, NaiveDate::from_ymd_opt(2030, 1, 31));
        for other in [
            payment("requires_payment_method", json!("off_session"), &method),
            payment("succeeded", Value::Null, &method),
            payment("succeeded", json!("off_session"), &json!({ "id": "pm_2", "us_bank_account": { "last4": "6789" } })),
        ] {
            assert_eq!(kept_card(&other, None), About::Other);
        }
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
        assert_eq!(now("expired", Value::Null), Some(PageNow::Closed));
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
