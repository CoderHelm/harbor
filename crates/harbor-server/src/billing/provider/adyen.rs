//! Adyen, written against its public documentation for Checkout API version 72.
//! It has not been tried with a real account.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Months, NaiveDate, SecondsFormat, Utc};
use harbor_core::money;
use harbor_core::paying::Listed;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    About, Answer, AtDesk, CAPTURE_FAILED, Charge, Held, Keys, Look, MISSING, NOT_COLLECTED, Notice, Outcome, PageNow, PayPage, Payout, PayoutLine, Provider,
    Refund, RefundOutcome, Reply, Seen, StorePage, Whom, account_print, hmac_sha256, same, send, text,
};

const VERSION: &str = "v72";
/// Bank debits the bank can take back, and nobody can argue with that.
const DEBITS: &[&str] = &["ach", "sepadirectdebit", "directdebit_GB", "eft_directdebit_CA", "eftpad"];
/// Waiting for somebody to hold a card to a terminal.
const AT_DESK: Duration = Duration::from_secs(170);

/// Where a club's account is. Kept with the account, since none of it is secret.
pub struct Place {
    merchant_account: String,
    /// The merchant accounts used before, which still have things to say about their payments.
    earlier: Vec<String>,
    live: bool,
    checkout: String,
    reports: String,
    devices: String,
    per_second: u32,
}

impl Place {
    /// The name of a report at Adyen's own address and for this account.
    pub(super) fn report_named<'a>(&self, url: &'a str) -> Option<&'a str> {
        let folder = format!("{}/reports/download/MerchantAccount/{}/", self.reports, self.merchant_account);
        url.strip_prefix(&folder).filter(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) && !f.contains(".."))
    }

    /// None when a live account has no prefix, or one that could lead somewhere else.
    pub fn read(settings: &Value) -> Option<Self> {
        let merchant_account = text(settings, "/merchant_account")?;
        let live = text(settings, "/environment").as_deref() == Some("live");
        let per_second = settings.get("per_second").and_then(Value::as_u64).unwrap_or(8).clamp(1, 10_000) as u32;
        let earlier: Vec<String> = text(settings, super::EARLIER).map(|e| e.split(',').map(Into::into).collect()).unwrap_or_default();
        let place = |checkout, reports, devices| {
            Some(Self { merchant_account: merchant_account.clone(), earlier: earlier.clone(), live, checkout, reports, devices, per_second })
        };
        if let Some(host) = super::pretend_host(settings) {
            return place(format!("{host}/checkout/{VERSION}"), host.clone(), host);
        }
        if !live {
            return place(format!("https://checkout-test.adyen.com/{VERSION}"), "https://ca-test.adyen.com".into(), "https://device-api-test.adyen.com".into());
        }
        let word = |v: &str| !v.is_empty() && v.len() <= 80 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let prefix = text(settings, "/live_prefix").filter(|p| word(p))?;
        let region = match text(settings, "/region").as_deref() {
            Some("us") => "-us",
            Some("au") => "-au",
            Some("nea") => "-nea",
            _ => "",
        };
        place(
            format!("https://{prefix}-checkout-live.adyenpayments.com/checkout/{VERSION}"),
            "https://ca-live.adyen.com".into(),
            format!("https://device-api-live{region}.adyen.com"),
        )
    }
}

pub struct Adyen {
    pub keys: Keys,
    pub http: reqwest::Client,
    pub place: Place,
}

/// Safe inside a path or a query.
fn escaped(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// What Adyen calls a card, or a debit from a bank account in this currency.
fn allowed(kind: &str, currency: &str) -> &'static str {
    match (kind, currency) {
        ("bank", "USD") => "ach",
        ("bank", "GBP") => "directdebit_GB",
        ("bank", "CAD") => "eft_directdebit_CA",
        ("bank", _) => "sepadirectdebit",
        _ => "scheme",
    }
}

fn word(v: &str) -> String {
    let mut c = v.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The last day of `3/2030` or `03/2030`.
fn expiry(text: &str) -> Option<NaiveDate> {
    let (month, year) = text.split_once('/')?;
    let year: i32 = year.trim().parse().ok()?;
    let first = NaiveDate::from_ymd_opt(if year < 100 { 2000 + year } else { year }, month.trim().parse().ok()?, 1)?;
    first.checked_add_months(Months::new(1))?.pred_opt()
}

fn charge_body(account: &str, c: &Charge) -> Value {
    json!({
        "merchantAccount": account,
        "amount": { "value": c.amount_minor, "currency": c.currency },
        "reference": c.reference,
        "paymentMethod": { "storedPaymentMethodId": c.token },
        "shopperReference": c.payer,
        "shopperInteraction": "ContAuth",
        "recurringProcessingModel": if c.scheduled { "Subscription" } else { "UnscheduledCardOnFile" },
    })
}

fn declined(v: &Value, provider_ref: Option<String>) -> Outcome {
    let said = text(v, "/refusalReason").unwrap_or_else(|| "The bank said no.".into());
    Outcome::Declined { provider_ref, code: codes(v), text: said }
}

/// Every code there is for why a payment was refused. The bank's own is only there when the
/// club switched it on at Adyen, and one that says how the payment was approved is no reason.
fn codes(v: &Value) -> String {
    let own = text(v, "/refusalReasonCode").or_else(|| extra(v, "refusalReasonCode")).filter(|c| c != "0");
    let first = |t: String| t.split([' ', ':']).next().filter(|c| !c.is_empty() && *c != "00").map(Into::into);
    let raw = extra(v, "refusalCodeRaw").or_else(|| extra(v, "refusalReasonRaw")).and_then(first).map(|c: String| format!("raw:{c}"));
    let advice = extra(v, "merchantAdviceCode").and_then(first).map(|c| format!("advice:{c}"));
    let updater =
        extra(v, "realtimeAccountUpdaterStatus").filter(|s| ["CloseAccount", "ContactCardAccountHolder"].contains(&s.as_str())).map(|s| format!("updater:{s}"));
    let all: Vec<String> = [own, raw, advice, updater].into_iter().flatten().collect();
    if all.is_empty() { "refused".into() } else { all.join(" ") }
}

/// What the answer to a charge says about the money.
fn paid(v: &Value) -> Answer {
    let provider_ref = text(v, "/pspReference");
    let unread = |why: &str| Answer::Unknown { why: why.into() };
    Answer::Charge(match (text(v, "/resultCode").as_deref(), provider_ref) {
        (Some("Authorised"), Some(provider_ref)) => match (v.pointer("/amount/value").and_then(Value::as_i64), text(v, "/amount/currency")) {
            (Some(amount_minor), Some(currency)) => Outcome::Paid { provider_ref, amount_minor, currency },
            // The notice that follows always names the amount.
            _ => Outcome::Pending { provider_ref },
        },
        (Some("Received" | "Pending"), Some(provider_ref)) => Outcome::Pending { provider_ref },
        (Some("Refused" | "Cancelled"), provider_ref) => declined(v, provider_ref),
        (Some("RedirectShopper" | "ChallengeShopper" | "IdentifyShopper"), provider_ref) => {
            Outcome::Declined { provider_ref, code: "authentication_required".into(), text: "The bank wants the card holder to confirm this in person.".into() }
        }
        // "Error" is Adyen's word for a payment that ended without an answer from the bank.
        _ => return unread("Adyen could not say what became of this."),
    })
}

/// Whom a refusal is about, by Adyen's page on error codes. A code that can mean either is left out.
fn whom(status: u16, code: &str) -> Whom {
    match (status, code) {
        // Not allowed, no recurring payments, and a merchant account that is not known or not the key's.
        (_, "010" | "107" | "901" | "931" | "950") => Whom::Club,
        (_, "905" | "905_1") => Whom::Kind,
        // The stored way to pay, or the payer it belongs to, is not there.
        (_, "180" | "183" | "800" | "802" | "803" | "803_3" | "805" | "806") => Whom::Payer,
        (401 | 403, _) => Whom::Club,
        _ => Whom::Odd,
    }
}

/// A reply that is not a yes. Only one that says nothing was done may be taken as a no.
fn trouble(reply: &Reply) -> Answer {
    let why = text(&reply.body, "/message").unwrap_or_else(|| format!("Adyen answered {}.", reply.status));
    let code = text(&reply.body, "/errorCode").unwrap_or_default();
    match reply.status {
        // A request with this key was handled before, or still is.
        _ if reply.retry || code == "704" => Answer::Unknown { why },
        400 | 401 | 403 | 404 | 422 => Answer::Refused { why, about: whom(reply.status, &code) },
        _ => Answer::Unknown { why },
    }
}

fn read_charge(reply: &Reply) -> Answer {
    if (200..300).contains(&reply.status) { paid(&reply.body) } else { trouble(reply) }
}

fn read_refund(reply: &Reply) -> Answer {
    if (200..300).contains(&reply.status) {
        return match text(&reply.body, "/pspReference") {
            Some(provider_ref) => Answer::Refund(RefundOutcome::Accepted { provider_ref }),
            None => Answer::Unknown { why: "Adyen's answer could not be read.".into() },
        };
    }
    match trouble(reply) {
        // More than what is left of the payment, or one that cannot be given back.
        Answer::Refused { why, .. } if reply.status == 422 => Answer::Refund(RefundOutcome::Failed { provider_ref: None, why }),
        other => other,
    }
}

fn stored_method(v: &Value) -> Option<Listed> {
    let token = text(v, "/id")?;
    let kind = if text(v, "/type").as_deref() == Some("scheme") { "card" } else { "bank" };
    let ending = text(v, "/lastFour").or_else(|| ["/iban", "/bankAccountNumber"].iter().find_map(|p| text(v, p)));
    let last_four = ending.map(|t| t.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<String>());
    let brand = text(v, "/name").or_else(|| text(v, "/brand")).unwrap_or_else(|| if kind == "card" { "Card" } else { "Bank account" }.into());
    let month = text(v, "/expiryMonth").zip(text(v, "/expiryYear")).map(|(m, y)| format!("{m}/{y}"));
    let models = v.get("supportedRecurringProcessingModels").and_then(Value::as_array);
    Some(Listed {
        token,
        kind: kind.into(),
        label: last_four.as_ref().map_or_else(|| word(&brand), |four| format!("{} ending {four}", word(&brand))),
        last_four,
        expires_on: month.as_deref().and_then(expiry),
        // Without a list there is nothing to say it may not be used.
        recurring: models.is_none_or(|m| m.iter().any(|x| x == "Subscription")),
        same_account: None,
    })
}

/// What a standard notice is signed over.
fn payload(item: &Value) -> String {
    let get = |path: &str| match item.pointer(path) {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    ["/pspReference", "/originalReference", "/merchantAccountCode", "/merchantReference", "/amount/value", "/amount/currency", "/eventCode", "/success"]
        .map(get)
        .join(":")
}

fn signed(over: &[u8], signature: &str, key: &str) -> bool {
    use base64::Engine;
    let Ok(key) = hex::decode(key.trim()) else { return false };
    !key.is_empty() && same(signature.trim().as_bytes(), base64::prelude::BASE64_STANDARD.encode(hmac_sha256(&key, over)).as_bytes())
}

fn extra(item: &Value, name: &str) -> Option<String> {
    item.get("additionalData")?.get(name)?.as_str().filter(|t| !t.is_empty()).map(Into::into)
}

fn seen(item: &Value) -> Seen {
    let debit = text(item, "/paymentMethod").is_some_and(|m| DEBITS.contains(&m.as_str()));
    Seen {
        payer: ["shopperReference", "tokenization.shopperReference", "recurring.shopperReference"].iter().find_map(|n| extra(item, n)),
        kind: Some(if debit { "bank" } else { "card" }.into()),
        payment_ref: text(item, "/originalReference"),
        amount_minor: item.pointer("/amount/value").and_then(Value::as_i64),
        at: text(item, "/eventDate").and_then(|t| DateTime::parse_from_rfc3339(&t).ok()).map(Into::into),
        on_file: extra(item, "shopperInteraction").map(|i| i == "ContAuth"),
    }
}

/// The payment a later notice is about. When Adyen leaves out its reference, there is still the
/// one Harbor gave the payment, and the one of the notice, which may be known from an earlier one.
fn payment_of(item: &Value, provider_ref: &str) -> String {
    text(item, "/originalReference").or_else(|| text(item, "/merchantReference").filter(|r| r.parse::<Uuid>().is_ok())).unwrap_or_else(|| provider_ref.into())
}

fn dispute(item: &Value, second: bool, state: &str) -> About {
    let Some(provider_ref) = text(item, "/pspReference") else { return About::Unknown };
    let payment_ref = payment_of(item, &provider_ref);
    // Without an amount nothing can be counted, and a person has to look.
    let amount_minor = item.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0);
    // The money can leave a second time after a dispute was won, so that is a dispute of its own.
    let provider_ref = if second { format!("{provider_ref}-second") } else { provider_ref };
    let (reason, code) = (text(item, "/reason"), extra(item, "chargebackReasonCode"));
    About::Dispute { payment_ref, provider_ref, amount_minor, state: state.into(), reason, code, answer_by: answer_by(item) }
}

fn answer_by(item: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&extra(item, "defensePeriodEndsAt")?).ok().map(Into::into)
}

/// What a notice is about, when the notice itself says it all.
fn about(item: &Value) -> About {
    let kind = text(item, "/eventCode").unwrap_or_default();
    let yes = item.get("success").is_some_and(|v| v == "true" || v == &json!(true));
    // A cancel is named after the payment it stops.
    let reference = text(item, "/merchantReference").and_then(|t| t.strip_prefix("cancel-").unwrap_or(&t).parse::<Uuid>().ok());
    let Some(provider_ref) = text(item, "/pspReference") else { return About::Unknown };
    let original = text(item, "/originalReference").unwrap_or_else(|| provider_ref.clone());
    let amount = item.pointer("/amount/value").and_then(Value::as_i64).zip(text(item, "/amount/currency"));
    let reason = || text(item, "/reason").unwrap_or_else(|| "Adyen gave no reason.".into());
    let failed = |code: &str, provider_ref: String| About::Charge {
        reference,
        provider_ref: provider_ref.clone(),
        outcome: Outcome::Declined { provider_ref: Some(provider_ref), code: code.into(), text: reason() },
    };
    let debit = text(item, "/paymentMethod").is_some_and(|m| DEBITS.contains(&m.as_str()));
    let status = extra(item, "disputeStatus");
    match kind.as_str() {
        "AUTHORISATION" => match (yes, amount) {
            (true, Some((0, _))) => {
                match (reference, extra(item, "tokenization.storedPaymentMethodId").or_else(|| extra(item, "recurring.recurringDetailReference"))) {
                    (Some(reference), Some(token)) => {
                        let method = text(item, "/paymentMethod").unwrap_or_default();
                        let brand = if debit { "Bank account".to_string() } else { word(&method) };
                        About::Stored {
                            reference,
                            token,
                            payer: extra(item, "tokenization.shopperReference")
                                .or_else(|| extra(item, "recurring.shopperReference"))
                                .or_else(|| extra(item, "shopperReference")),
                            kind: if debit { "bank" } else { "card" }.into(),
                            label: extra(item, "cardSummary").map_or_else(|| brand.clone(), |four| format!("{brand} ending {four}")),
                            expires_on: extra(item, "expiryDate").as_deref().and_then(expiry),
                            same_account: None,
                            at: seen(item).at,
                            current: None,
                        }
                    }
                    _ => About::Other,
                }
            }
            (true, Some((amount_minor, currency))) => {
                About::Charge { reference, provider_ref: provider_ref.clone(), outcome: Outcome::Paid { provider_ref, amount_minor, currency } }
            }
            (false, _) => {
                let code = codes(item);
                About::Charge {
                    reference,
                    provider_ref: provider_ref.clone(),
                    outcome: Outcome::Declined { provider_ref: Some(provider_ref), code, text: reason() },
                }
            }
            _ => About::Unknown,
        },
        "PENDING" if yes => About::Charge { reference, provider_ref: provider_ref.clone(), outcome: Outcome::Pending { provider_ref } },
        // A bank debit is over. For a card, Adyen can try again by itself for ten days.
        "CAPTURE_FAILED" if debit => {
            let own = Some(codes(item)).filter(|c| c != "refused");
            failed(&own.into_iter().chain([CAPTURE_FAILED.into()]).collect::<Vec<_>>().join(" "), original)
        }
        // The money can still come after this one, also for a bank debit.
        "CAPTURE_FAILED" | "SETTLED_REVERSED" | "CAPTURE" => match amount.filter(|_| yes || kind != "CAPTURE") {
            Some((amount_minor, _)) if !debit || kind == "SETTLED_REVERSED" => About::Dispute {
                provider_ref: format!("{NOT_COLLECTED}{}", payment_of(item, &provider_ref)),
                payment_ref: payment_of(item, &provider_ref),
                amount_minor,
                state: if kind == "CAPTURE" { "won" } else { "open" }.into(),
                reason: Some(if kind == "SETTLED_REVERSED" { MISSING.into() } else { reason() }),
                code: Some("capture_failed".into()),
                answer_by: None,
            },
            _ if kind == "CAPTURE" => About::Other,
            _ => About::Unknown,
        },
        "CANCELLATION" | "TECHNICAL_CANCEL" if yes => failed("cancelled", original),
        "REFUND" | "REFUND_FAILED" | "REFUNDED_REVERSED" => {
            let outcome = if kind == "REFUND" && yes {
                RefundOutcome::Done { provider_ref: provider_ref.clone() }
            } else {
                RefundOutcome::Failed { provider_ref: Some(provider_ref.clone()), why: reason() }
            };
            About::Refund { reference, provider_ref, outcome }
        }
        // A bank that takes a debit back has the last word. A card payment can still be defended.
        "CHARGEBACK" => dispute(item, false, if debit || matches!(status.as_deref(), Some("Lost" | "Accepted")) { "lost" } else { "open" }),
        "SECOND_CHARGEBACK" => dispute(item, true, "lost"),
        "CHARGEBACK_REVERSED" => dispute(item, false, if status.as_deref() == Some("Won") { "won" } else { "back" }),
        "PREARBITRATION_WON" | "SCHEME_ARBITRATION_WON" | "ISSUER_RESPONSE_TIMEFRAME_EXPIRED" => dispute(item, false, "won"),
        "PREARBITRATION_ISSUER_WITHDRAWN" if status.as_deref() == Some("Won") => dispute(item, false, "won"),
        // Only the time to answer is over. No money moves with it.
        "DISPUTE_DEFENSE_PERIOD_ENDED" => dispute(item, false, "ended"),
        // It comes for a question of the bank too, so no dispute is opened by it.
        "INFORMATION_SUPPLIED" => match dispute(item, false, "answered") {
            About::Dispute { payment_ref, provider_ref, state, reason, code, answer_by, .. } => {
                About::Dispute { payment_ref, provider_ref, amount_minor: 0, state, reason, code, answer_by }
            }
            other => other,
        },
        "PREARBITRATION_LOST" | "SCHEME_ARBITRATION_LOST" => dispute(item, false, "lost_again"),
        "NOTIFICATION_OF_CHARGEBACK" | "NOTIFICATION_OF_FRAUD" | "REQUEST_FOR_INFORMATION" => {
            let (kind, code) = match kind.as_str() {
                "NOTIFICATION_OF_FRAUD" => ("fraud_report", "nofReasonCode"),
                "REQUEST_FOR_INFORMATION" => ("inquiry", "rfiReasonCode"),
                _ => ("incoming", "chargebackReasonCode"),
            };
            About::Warned { payment_ref: payment_of(item, &provider_ref), kind: kind.into(), code: extra(item, code), answer_by: answer_by(item) }
        }
        "CANCELLATION"
        | "TECHNICAL_CANCEL"
        | "RECURRING_CONTRACT"
        | "OFFER_CLOSED"
        | "ORDER_OPENED"
        | "ORDER_CLOSED"
        | "EXPIRE"
        | "ISSUER_COMMENTS"
        | "PREARBITRATION_OPEN"
        | "SCHEME_ARBITRATION" => About::Other,
        _ => About::Unknown,
    }
}

fn cell(row: &csv::StringRecord, at: &HashMap<String, usize>, name: &str) -> String {
    at.get(name).and_then(|n| row.get(*n)).unwrap_or_default().trim().to_string()
}

/// The kind of a notice that brought a dispute report.
const DISPUTE_REPORT: &str = "DISPUTE_REPORT";

/// What a row of a dispute report is called in a notice. None for one that moves no money and asks for nothing.
fn event_of(record: &str) -> Option<&str> {
    Some(match record {
        "RequestForInformation" => "REQUEST_FOR_INFORMATION",
        "NotificationOfFraud" => "NOTIFICATION_OF_FRAUD",
        "NotificationOfChargeback" => "NOTIFICATION_OF_CHARGEBACK",
        "Chargeback" => "CHARGEBACK",
        "SecondChargeback" => "SECOND_CHARGEBACK",
        "ChargebackReversed" => "CHARGEBACK_REVERSED",
        "PreArbitrationWon" => "PREARBITRATION_WON",
        "PreArbitrationLost" => "PREARBITRATION_LOST",
        "InformationSupplied" => "INFORMATION_SUPPLIED",
        "AcquirerPreArbitrationUploaded" => return None,
        other => other,
    })
}

/// Reads a dispute report. Each row becomes the notice Adyen sends of the same thing, with the same id, so whichever is
/// read first counts.
pub fn disputes(bytes: &[u8], account: &str) -> Result<Vec<Notice>, String> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
    let at = columns(&mut reader, &["Psp Reference", "Record Type", "Dispute PSP Reference", "Dispute Currency", "Dispute Amount"], "dispute")?;
    let mut out = Vec::new();
    for (n, row) in reader.records().enumerate() {
        let row = row.map_err(|e| e.to_string())?;
        let get = |name: &str| cell(&row, &at, name);
        let theirs = get("Merchant Account");
        if !theirs.is_empty() && theirs != account {
            return Err(format!("Line {} is about the merchant account {theirs}.", n + 2));
        }
        let (record, dispute_ref, payment_ref) = (get("Record Type"), get("Dispute PSP Reference"), get("Psp Reference"));
        let Some(event) = event_of(&record) else { continue };
        if dispute_ref.is_empty() || payment_ref.is_empty() {
            return Err(format!("Line {} does not say which dispute or which payment it is about.", n + 2));
        }
        let (currency, paid_in, amount) = (get("Dispute Currency"), get("Payment Currency"), get("Dispute Amount"));
        let mut item = json!({
            "eventCode": event, "success": "true", "pspReference": dispute_ref, "originalReference": payment_ref, "merchantReference": get("Merchant Reference"),
            "paymentMethod": get("Payment Method"), "reason": get("Dispute Reason"),
            "additionalData": {
                "disputeStatus": get("Status"), "chargebackReasonCode": get("CB Reason Code"), "nofReasonCode": get("NoF Reason Code"), "rfiReasonCode": get("RFI Reason Code"),
            },
        });
        // In another currency than the payment it cannot be counted against it.
        if !amount.is_empty() && (paid_in.is_empty() || paid_in == currency) {
            let value = money::parse(amount.trim_start_matches('-'), &currency).map_err(|e| format!("Line {}: Dispute Amount {e}.", n + 2))?;
            item["amount"] = json!({ "value": value, "currency": currency });
        }
        out.push(Notice { id: format!("{event}:{dispute_ref}:true"), kind: event.into(), about: about(&item), seen: seen(&item) });
    }
    Ok(out)
}

/// Where each column of a report is, by its heading.
fn columns(reader: &mut csv::Reader<&[u8]>, needed: &[&str], report: &str) -> Result<HashMap<String, usize>, String> {
    let headings = reader.headers().map_err(|e| e.to_string())?;
    let at: HashMap<String, usize> = headings.iter().enumerate().map(|(n, h)| (h.trim_start_matches('\u{feff}').trim().to_string(), n)).collect();
    match needed.iter().find(|name| !at.contains_key(**name)) {
        Some(name) => Err(format!("The column {name} is missing from the {report} report.")),
        None => Ok(at),
    }
}

/// Reads a settlement details report. Each batch in it is one payout.
pub fn settlement(bytes: &[u8], account: &str) -> Result<Vec<Payout>, String> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
    let needed = ["Psp Reference", "Type", "Batch Number", "Net Currency", "Net Debit (NC)", "Net Credit (NC)", "Creation Date"];
    let at = columns(&mut reader, &needed, "settlement")?;
    let mut out: Vec<Payout> = Vec::new();
    for (n, row) in reader.records().enumerate() {
        let row = row.map_err(|e| e.to_string())?;
        let get = |name: &str| cell(&row, &at, name);
        let theirs = get("Merchant Account");
        if !theirs.is_empty() && theirs != account {
            return Err(format!("Line {} is about the merchant account {theirs}.", n + 2));
        }
        let (net_in, gross_in, batch, kind) = (get("Net Currency"), get("Gross Currency"), get("Batch Number"), get("Type"));
        if batch.is_empty() || kind.is_empty() {
            continue;
        }
        let amount = |credit: &str, debit: &str, currency: &str| -> Result<i64, String> {
            let one = |name: &str| match get(name) {
                v if v.is_empty() => Ok(0),
                v => money::parse(&v, currency).map_err(|e| format!("Line {}: {name} {e}.", n + 2)),
            };
            Ok(one(credit)? - one(debit)?)
        };
        let net = amount("Net Credit (NC)", "Net Debit (NC)", &net_in)?;
        let day = get("Creation Date").get(..10).and_then(|d| d.parse::<NaiveDate>().ok()).ok_or_else(|| format!("Line {} has no date.", n + 2))?;
        let provider_ref = format!("{account}-{batch}");
        let p = match out.iter().position(|p| p.provider_ref == provider_ref) {
            Some(i) => &mut out[i],
            None => {
                out.push(Payout { provider_ref, arrived_on: day, net_minor: 0, currency: net_in.clone(), lines: Vec::new() });
                let last = out.len() - 1;
                &mut out[last]
            }
        };
        if kind == "MerchantPayout" {
            (p.arrived_on, p.net_minor) = (day, p.net_minor - net);
            continue;
        }
        let gross = if gross_in == net_in { amount("Gross Credit (GC)", "Gross Debit (GC)", &gross_in)? } else { net };
        let word = kind.clone();
        let (kind, provider_ref) = match kind.as_str() {
            "Settled" | "SettledBulk" => ("payment", get("Psp Reference")),
            "CaptureFailed" | "SettledReversed" => ("dispute", format!("{NOT_COLLECTED}{}", get("Psp Reference"))),
            "Refunded" | "RefundedReversed" | "RefundFailed" => ("refund", get("Modification Reference")),
            "Chargeback" | "ChargebackReversed" => ("dispute", get("Modification Reference")),
            "SecondChargeback" => ("dispute", format!("{}-second", get("Modification Reference"))),
            "Fee" | "MiscCosts" | "InvoiceDeduction" => ("fee", String::new()),
            _ => ("other", get("Psp Reference")),
        };
        // A line that is only a cost has no gross amount of its own.
        let gross_minor = if kind == "fee" { net } else { gross };
        p.lines.push(PayoutLine {
            line_ref: (n + 2).to_string(),
            kind: kind.into(),
            what: (kind == "fee").then_some(word),
            provider_ref: Some(provider_ref).filter(|r| !r.is_empty()),
            payment_ref: Some(get("Psp Reference")).filter(|r| !r.is_empty()),
            gross_minor,
            fee_minor: if kind == "fee" { 0 } else { gross_minor - net },
        });
    }
    // A batch without its payout row has not been paid out yet.
    out.retain(|p| p.net_minor != 0 || p.lines.is_empty());
    Ok(out)
}

/// The number of one message to a terminal, which can hold ten letters and digits.
fn service_id(of: Uuid, what: char) -> String {
    let id = of.simple().to_string();
    format!("{what}{}", &id[id.len() - 9..])
}

fn message(category: &str, service: &str, device: &str, name: &str, body: Value) -> Value {
    json!({ "SaleToPOIRequest": {
        "MessageHeader": { "ProtocolVersion": "3.0", "MessageClass": "Service", "MessageCategory": category, "MessageType": "Request", "SaleID": "Harbor", "ServiceID": service, "POIID": device },
        name: body,
    }})
}

fn field(coded: &str, name: &str) -> Option<String> {
    coded.split('&').find_map(|p| p.split_once('=').filter(|p| p.0 == name).map(|p| p.1.replace('+', " ").replace("%20", " "))).filter(|v| !v.is_empty())
}

/// What a terminal says about a payment.
fn at_terminal(v: &Value, currency: &str) -> Answer {
    let coded = text(v, "/Response/AdditionalResponse").unwrap_or_default();
    // The part after the dot is Adyen's own reference for the payment.
    let provider_ref =
        text(v, "/POIData/POITransactionID/TransactionID").and_then(|t| t.split_once('.').map(|p| p.1.to_string())).or_else(|| field(&coded, "pspReference"));
    match (text(v, "/Response/Result").as_deref(), provider_ref) {
        (Some("Success"), Some(provider_ref)) => {
            let amount = v.pointer("/PaymentResult/AmountsResp/AuthorizedAmount").map(Value::to_string).and_then(|t| money::parse(&t, currency).ok());
            match amount {
                Some(amount_minor) => Answer::Charge(Outcome::Paid { provider_ref, amount_minor, currency: currency.into() }),
                None => Answer::Charge(Outcome::Pending { provider_ref }),
            }
        }
        (Some("Failure"), provider_ref) => {
            let why = field(&coded, "refusalReason").or_else(|| text(v, "/Response/ErrorCondition")).unwrap_or_else(|| "The terminal said no.".into());
            Answer::Charge(Outcome::Declined { provider_ref, code: "terminal".into(), text: why })
        }
        _ => Answer::Unknown { why: "The terminal's answer could not be read.".into() },
    }
}

impl Adyen {
    async fn post(&self, url: String, body: &Value, key: Option<String>, wait: Option<Duration>) -> Result<Reply, Answer> {
        let mut request = self.http.post(url).header("x-api-key", &self.keys.api_key).json(body);
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        if let Some(wait) = wait {
            request = request.timeout(wait);
        }
        send(request).await
    }

    async fn page(&self, of: &str, body: &Value, key: Uuid) -> Answer {
        match self.post(format!("{}/{of}", self.place.checkout), body, Some(key.to_string()), None).await {
            Ok(reply) if (200..300).contains(&reply.status) => match (text(&reply.body, "/url"), text(&reply.body, "/id")) {
                (Some(url), Some(provider_ref)) => Answer::Page { url, provider_ref },
                _ => Answer::Unknown { why: "Adyen did not give a page.".into() },
            },
            Ok(reply) => trouble(&reply),
            Err(answer) => answer,
        }
    }

    /// Everything Adyen holds for one payer in one merchant account.
    async fn held(&self, account: &str, payer: &str) -> Result<Vec<Listed>, Answer> {
        let url = format!("{}/storedPaymentMethods?merchantAccount={}&shopperReference={}", self.place.checkout, escaped(account), escaped(payer));
        let reply = send(self.http.get(url).header("x-api-key", &self.keys.api_key)).await?;
        if reply.status != 200 {
            return Err(trouble(&reply));
        }
        match reply.body.get("storedPaymentMethods") {
            Some(Value::Array(list)) => Ok(list
                .iter()
                .filter_map(|v| {
                    let number = text(v, "/iban").or_else(|| text(v, "/bankAccountNumber"));
                    let bank = text(v, "/bankLocationId").unwrap_or_default();
                    let same_account = number.map(|n| account_print(&self.keys.notice_secret, &[account, &bank, &n]));
                    Some(Listed { same_account, ..stored_method(v)? })
                })
                .collect()),
            None | Some(Value::Null) if reply.body.is_object() => Ok(Vec::new()),
            _ => Err(Answer::Unknown { why: "Adyen's list could not be read.".into() }),
        }
    }

    /// Fetches a report a notice named, from Adyen's own address and for this account only.
    async fn report(&self, url: &str) -> Result<About, Answer> {
        let Some(named) = self.place.report_named(url) else { return Ok(About::ReportElsewhere { item: Value::Null }) };
        let read: fn(&[u8], &str) -> Result<About, String> = match named {
            _ if !named.ends_with(".csv") => return Ok(About::Other),
            _ if named.starts_with("settlement_detail_report") => |bytes, account| settlement(bytes, account).map(About::Payouts),
            _ if named.starts_with("dispute_report") => |bytes, account| disputes(bytes, account).map(About::Disputes),
            _ => return Ok(About::Other),
        };
        let key = if self.keys.report_key.is_empty() { &self.keys.api_key } else { &self.keys.report_key };
        let bytes = super::fetch(self.http.get(url).header("x-api-key", key)).await?;
        read(&bytes, &self.place.merchant_account).map_err(Answer::refused)
    }

    async fn item(&self, item: &Value) -> Result<Notice, Answer> {
        let signature = extra(item, "hmacSignature").unwrap_or_default();
        if !signed(payload(item).as_bytes(), &signature, &self.keys.notice_secret) {
            return Err(Answer::refused("The signature is not right."));
        }
        let account = text(item, "/merchantAccountCode").unwrap_or_default();
        let earlier = account != self.place.merchant_account;
        if earlier && !self.place.earlier.contains(&account) {
            return Err(Answer::refused("The notice is about another merchant account."));
        }
        let kind = text(item, "/eventCode").unwrap_or_default();
        let id = format!(
            "{kind}:{}:{}",
            text(item, "/pspReference").unwrap_or_default(),
            item.get("success").map(|v| v.to_string().replace('"', "")).unwrap_or_default()
        );
        let about = match kind.as_str() {
            "REPORT_AVAILABLE" => match self.report(&text(item, "/reason").unwrap_or_default()).await.map_err(Answer::for_a_notice)? {
                About::ReportElsewhere { .. } => About::ReportElsewhere { item: item.clone() },
                about => about,
            },
            _ => about(item),
        };
        // Without the details in the notice, what was stored is asked for.
        let about = match about {
            // What was stored at an earlier account cannot be charged at this one.
            About::Stored { .. } if earlier => About::Other,
            About::Other if !earlier && kind == "AUTHORISATION" && item.pointer("/amount/value") == Some(&json!(0)) => {
                self.just_stored(item).await.map_err(Answer::for_a_notice)?
            }
            About::Stored { reference, token, payer: Some(payer), kind, label, expires_on, at, current, .. } if kind == "bank" => {
                let list = self.held(&self.place.merchant_account, &payer).await.map_err(Answer::for_a_notice)?;
                let same_account = list.into_iter().find(|l| l.token == token).and_then(|l| l.same_account);
                About::Stored { reference, token, payer: Some(payer), kind, label, expires_on, same_account, at, current }
            }
            other => other,
        };
        let kind = if matches!(about, About::Disputes(_)) { DISPUTE_REPORT.into() } else { kind };
        Ok(Notice { id, kind, about, seen: seen(item) })
    }

    async fn just_stored(&self, item: &Value) -> Result<About, Answer> {
        let yes = item.get("success").is_some_and(|v| v == "true" || v == &json!(true));
        let payer = extra(item, "shopperReference").or_else(|| extra(item, "recurring.shopperReference"));
        let (true, Some(reference), Some(payer)) = (yes, text(item, "/merchantReference").and_then(|t| t.parse().ok()), payer) else { return Ok(About::Other) };
        let list = self.held(&self.place.merchant_account, &payer).await?;
        // Asking later gives the same list. With none there it may only be too early.
        let one = match list.as_slice() {
            [one] => one,
            [] => return Err(Answer::Unknown { why: "Adyen has no stored way to pay for this person yet.".into() }),
            _ => return Ok(About::WhichCard { reference }),
        };
        Ok(About::Stored {
            reference,
            token: one.token.clone(),
            payer: Some(payer),
            kind: one.kind.clone(),
            label: one.label.clone(),
            expires_on: one.expires_on,
            same_account: one.same_account.clone(),
            at: seen(item).at,
            current: None,
        })
    }

    /// A notice about a stored method, which is signed as a whole.
    async fn token_notice(&self, headers: &HashMap<String, String>, body: &[u8], v: &Value) -> Answer {
        let key = if self.keys.token_secret.is_empty() { &self.keys.notice_secret } else { &self.keys.token_secret };
        if !signed(body, headers.get("hmacsignature").map(String::as_str).unwrap_or_default(), key) {
            return Answer::refused("The signature is not right.");
        }
        let kind = text(v, "/type").unwrap_or_default();
        // This one names no merchant account. The new number in it is never kept.
        if kind == "ach.notificationOfChange" {
            let payment_ref = text(v, "/data/pspReference");
            let code = text(v, "/data/notificationOfChange/reasonCode").unwrap_or_else(|| "changed".into());
            let id = format!("{kind}:{}:{code}", payment_ref.as_deref().unwrap_or_default());
            let about = About::NewDetails { payment_ref, payer: text(v, "/data/shopperReference"), code };
            return Answer::Notices(vec![Notice { id, kind, about, seen: Seen::default() }]);
        }
        if text(v, "/data/merchantAccount").as_deref() != Some(&self.place.merchant_account) {
            return Answer::refused("The notice is about another merchant account.");
        }
        let id = format!("{kind}:{}:{}", text(v, "/eventId").unwrap_or_default(), text(v, "/data/storedPaymentMethodId").unwrap_or_default());
        let about = match (kind.as_str(), text(v, "/data/storedPaymentMethodId")) {
            ("recurring.token.disabled", Some(token)) => About::Gone { token, payer: text(v, "/data/shopperReference") },
            // It says that something changed and not what, so that is asked for.
            ("recurring.token.updated", Some(token)) => match text(v, "/data/shopperReference") {
                Some(payer) => match self.held(&self.place.merchant_account, &payer).await {
                    Ok(list) => match list.into_iter().find(|l| l.token == token) {
                        Some(l) => About::Renewed { token, label: Some(l.label), last_four: l.last_four, expires_on: l.expires_on },
                        None => About::Other,
                    },
                    Err(answer) => return answer.for_a_notice(),
                },
                None => About::Unknown,
            },
            ("recurring.token.created" | "recurring.token.alreadyExisting", _) => About::Other,
            _ => About::Unknown,
        };
        Answer::Notices(vec![Notice { id, kind, about, seen: Seen::default() }])
    }

    async fn terminal(&self, desk: &AtDesk, category: &str, service: &str, name: &str, body: Value) -> Result<Value, Answer> {
        let url = format!("{}/v1/merchants/{}/devices/{}/sync", self.place.devices, escaped(&self.place.merchant_account), escaped(&desk.device));
        let reply = self.post(url, &message(category, service, &desk.device, name, body), None, Some(AT_DESK)).await?;
        if !(200..300).contains(&reply.status) {
            return Err(trouble(&reply));
        }
        reply.body.get("SaleToPOIResponse").cloned().ok_or_else(|| Answer::Unknown { why: "The terminal gave no answer.".into() })
    }
}

impl Provider for Adyen {
    async fn charge(&self, c: &Charge) -> Answer {
        let url = format!("{}/payments", self.place.checkout);
        match self.post(url, &charge_body(&self.place.merchant_account, c), Some(c.reference.to_string()), None).await {
            Ok(reply) => read_charge(&reply),
            Err(answer) => answer,
        }
    }

    /// Adyen has no way to look a payment up by Harbor's reference. While the key is certainly
    /// remembered, the same request gives the first answer again. Later only a notice or the
    /// settlement report can tell, and nothing is sent.
    async fn charge_state(&self, c: &Charge) -> Answer {
        if Utc::now() - c.asked_at < super::KEYS_LAST {
            return self.charge(c).await;
        }
        Answer::Unknown { why: "Too much time has passed to ask Adyen again. Look for the payment in Adyen's own pages.".into() }
    }

    async fn refund(&self, r: &Refund) -> Answer {
        let url = format!("{}/payments/{}/refunds", self.place.checkout, escaped(&r.payment_ref));
        let body =
            json!({ "merchantAccount": self.place.merchant_account, "amount": { "value": r.amount_minor, "currency": r.currency }, "reference": r.reference });
        match self.post(url, &body, Some(r.reference.to_string()), None).await {
            Ok(reply) => read_refund(&reply),
            Err(answer) => answer,
        }
    }

    async fn refund_state(&self, r: &Refund) -> Answer {
        if Utc::now() - r.asked_at < super::KEYS_LAST {
            return self.refund(r).await;
        }
        Answer::Unknown { why: "Too much time has passed to ask Adyen again. Look for the refund in Adyen's own pages.".into() }
    }

    async fn store_page(&self, p: &StorePage) -> Answer {
        let body = json!({
            "merchantAccount": self.place.merchant_account,
            "amount": { "value": 0, "currency": p.currency },
            "reference": p.reference,
            "countryCode": p.country,
            "shopperReference": p.payer.clone().unwrap_or_else(|| p.account.to_string()),
            "shopperInteraction": "Ecommerce",
            "recurringProcessingModel": "Subscription",
            "storePaymentMethodMode": "enabled",
            "mode": "hosted",
            "returnUrl": p.return_url,
            "allowedPaymentMethods": [allowed(&p.kind, &p.currency)],
        });
        self.page("sessions", &body, p.reference).await
    }

    async fn pay_page(&self, p: &PayPage) -> Answer {
        let body = json!({
            "merchantAccount": self.place.merchant_account,
            "amount": { "value": p.amount_minor, "currency": p.currency },
            "reference": p.reference,
            "countryCode": p.country,
            "reusable": false,
            "returnUrl": p.return_url,
            "expiresAt": p.ends_at().to_rfc3339_opts(SecondsFormat::Secs, true),
            "allowedPaymentMethods": [allowed(&p.kind, &p.currency)],
        });
        self.page("paymentLinks", &body, p.reference).await
    }

    async fn pay_page_state(&self, p: &PayPage) -> Answer {
        let Some(page) = &p.page_ref else { return Answer::Unknown { why: "Adyen has not named the page yet.".into() } };
        let url = format!("{}/paymentLinks/{}", self.place.checkout, escaped(page));
        match send(self.http.get(url).header("x-api-key", &self.keys.api_key)).await {
            Ok(reply) if reply.status == 200 => match text(&reply.body, "/status").as_deref() {
                Some("active") => Answer::PageNow(PageNow::Open),
                Some("paymentPending") => Answer::PageNow(PageNow::Paying),
                Some("completed") => Answer::PageNow(PageNow::Done),
                // Adyen's documentation does not say what becomes of a payment that was begun before.
                Some("expired") => Answer::PageNow(PageNow::Closed),
                _ => Answer::Unknown { why: "Adyen did not say how the page stands.".into() },
            },
            Ok(reply) => trouble(&reply),
            Err(answer) => answer,
        }
    }

    /// What Adyen answers to the closing is not relied on. Only asking afterwards says how the page stands.
    async fn pay_page_close(&self, p: &PayPage) -> Answer {
        if let Some(page) = &p.page_ref {
            let url = format!("{}/paymentLinks/{}", self.place.checkout, escaped(page));
            let _ = send(self.http.patch(url).header("x-api-key", &self.keys.api_key).json(&json!({ "status": "expired" }))).await;
        }
        self.pay_page_state(p).await
    }

    async fn payouts(&self, _: NaiveDate, _: NaiveDate) -> Answer {
        Answer::refused("Adyen sends its settlement report by itself. Switch the report and its notice on in Adyen.")
    }

    async fn notice(&self, headers: &HashMap<String, String>, body: &[u8]) -> Answer {
        let Ok(v) = serde_json::from_slice::<Value>(body) else { return Answer::refused("The notice could not be read.") };
        let live = v.get("live").map(|l| l == "true" || l == &json!(true)).or_else(|| text(&v, "/environment").map(|e| e == "live"));
        if live.is_some_and(|l| l != self.place.live) {
            return Answer::refused("A test notice came to a live account, or the other way round.");
        }
        let Some(items) = v.get("notificationItems").and_then(Value::as_array) else { return self.token_notice(headers, body, &v).await };
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            match self.item(item.get("NotificationRequestItem").unwrap_or(&Value::Null)).await {
                Ok(notice) => out.push(notice),
                Err(answer) => return answer,
            }
        }
        Answer::Notices(out)
    }

    async fn cancel(&self, c: &Charge) -> Answer {
        let body = json!({ "merchantAccount": self.place.merchant_account, "paymentReference": c.reference, "reference": format!("cancel-{}", c.reference) });
        match self.post(format!("{}/cancels", self.place.checkout), &body, Some(format!("cancel-{}", c.reference)), None).await {
            Ok(reply) if (200..300).contains(&reply.status) => Answer::Works { note: "Adyen has taken the request and will say what came of it.".into() },
            Ok(reply) => trouble(&reply),
            Err(answer) => answer,
        }
    }

    async fn look(&self, look: &Look) -> Answer {
        let pause = Duration::from_secs(1) / self.place.per_second;
        let accounts: Vec<&str> = std::iter::once(self.place.merchant_account.as_str()).chain(look.other_accounts.iter().map(String::as_str)).collect();
        let mut out: Vec<Held> = Vec::with_capacity(look.payers.len());
        for payer in &look.payers {
            // The other accounts are only tried when the right one holds nothing.
            for account in &accounts {
                tokio::time::sleep(pause).await;
                match self.held(account, payer).await {
                    Ok(methods) if methods.is_empty() && *account != accounts[accounts.len() - 1] => {}
                    Ok(methods) => {
                        out.push(Held { payer: payer.clone(), account: (*account).into(), methods });
                        break;
                    }
                    // A key that may not read another account says nothing about the payer.
                    Err(Answer::Refused { .. }) if *account != accounts[0] => {
                        out.push(Held { payer: payer.clone(), account: accounts[0].into(), methods: Vec::new() });
                        break;
                    }
                    // What was found so far is kept, and the rest is asked for again later.
                    Err(Answer::Unknown { .. }) if !out.is_empty() => return Answer::Held(out),
                    Err(answer) => return answer,
                }
            }
        }
        Answer::Held(out)
    }

    async fn works(&self) -> Answer {
        match self.held(&self.place.merchant_account, "harbor-connection-test").await {
            Ok(_) => Answer::Works { note: format!("Adyen knows the merchant account {}.", self.place.merchant_account) },
            Err(answer) => answer,
        }
    }

    async fn desk_charge(&self, desk: &AtDesk) -> Answer {
        let c = &desk.charge;
        let amount = match money::format(c.amount_minor, &c.currency).parse::<serde_json::Number>() {
            Ok(n) => Value::Number(n),
            Err(_) => return Answer::refused("The amount cannot be sent to a terminal."),
        };
        let body = json!({
            "SaleData": { "SaleTransactionID": { "TransactionID": c.reference, "TimeStamp": c.asked_at.to_rfc3339_opts(SecondsFormat::Millis, true) } },
            "PaymentTransaction": { "AmountsReq": { "Currency": c.currency, "RequestedAmount": amount } },
        });
        match self.terminal(desk, "Payment", &service_id(c.reference, 'P'), "PaymentRequest", body).await {
            Ok(v) => at_terminal(v.get("PaymentResponse").unwrap_or(&Value::Null), &c.currency),
            Err(answer) => answer,
        }
    }

    async fn desk_state(&self, desk: &AtDesk) -> Answer {
        let body = json!({ "ReceiptReprintFlag": false, "MessageReference": { "SaleID": "Harbor", "ServiceID": service_id(desk.charge.reference, 'P'), "MessageCategory": "Payment" } });
        let v = match self.terminal(desk, "TransactionStatus", &service_id(Uuid::now_v7(), 'S'), "TransactionStatusRequest", body).await {
            Ok(v) => v,
            Err(answer) => return answer,
        };
        let status = v.get("TransactionStatusResponse").unwrap_or(&Value::Null);
        if let Some(said) = status.pointer("/RepeatedMessageResponse/RepeatedResponseMessageBody/PaymentResponse") {
            return at_terminal(said, &desk.charge.currency);
        }
        match text(status, "/Response/ErrorCondition").as_deref() {
            Some("InProgress") => Answer::Charge(Outcome::Begun),
            Some("NotFound") if Utc::now() - desk.charge.asked_at > super::READER_HEARS => Answer::Charge(Outcome::NotKnown),
            Some("NotFound") => Answer::Unknown { why: "The request may still reach the terminal.".into() },
            _ => Answer::Unknown { why: "The terminal did not say how the payment stands.".into() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key, notice and signature of the example in Adyen's documentation.
    const KEY: &str = "44782DEF547AAA06C910C43932B1EB0C71FC68D9D0C057550C48EC2ACF6BA056";

    fn example() -> Value {
        json!({
            "pspReference": "7914073381342284", "merchantAccountCode": "TestMerchant", "merchantReference": "TestPayment-1407325143704",
            "amount": { "value": 1130, "currency": "EUR" }, "eventCode": "AUTHORISATION", "success": "true",
        })
    }

    fn reply(status: u16, body: Value) -> Reply {
        Reply { status, body, retry: false }
    }

    #[test]
    fn the_signature_in_the_documentation_is_right() {
        let good = "coqCmt/IZ4E3CzPvMY8zTjQVL5hYJUiBRg8UU+iCWo0=";
        assert_eq!(payload(&example()), "7914073381342284::TestMerchant:TestPayment-1407325143704:1130:EUR:AUTHORISATION:true");
        assert!(signed(payload(&example()).as_bytes(), good, KEY));
        let mut other = example();
        other["amount"]["value"] = json!(1131);
        assert!(!signed(payload(&other).as_bytes(), good, KEY));
        assert!(!signed(payload(&example()).as_bytes(), good, ""));
        assert!(!signed(payload(&example()).as_bytes(), "", KEY));
    }

    #[test]
    fn only_a_clear_no_is_a_no() {
        let ok = reply(200, json!({ "resultCode": "Authorised", "pspReference": "R1", "amount": { "value": 12_900, "currency": "USD" } }));
        assert_eq!(read_charge(&ok), Answer::Charge(Outcome::Paid { provider_ref: "R1".into(), amount_minor: 12_900, currency: "USD".into() }));
        let no =
            |code: &str| reply(200, json!({ "resultCode": "Refused", "pspReference": "R2", "refusalReason": "Not enough balance", "refusalReasonCode": code }));
        assert!(matches!(read_charge(&no("12")), Answer::Charge(Outcome::Declined { code, .. }) if code == "12"));
        let both = json!({ "resultCode": "Refused", "refusalReasonCode": "2", "additionalData": { "refusalReasonRaw": "43 : Pickup card (stolen card)", "merchantAdviceCode": "03 : Do not try again" } });
        assert!(matches!(read_charge(&reply(200, both)), Answer::Charge(Outcome::Declined { code, .. }) if code == "2 raw:43 advice:03"));
        assert!(matches!(read_charge(&reply(200, json!({ "resultCode": "Received", "pspReference": "R3" }))), Answer::Charge(Outcome::Pending { .. })));
        for unclear in
            [reply(200, json!({ "resultCode": "Error", "pspReference": "R4" })), reply(200, Value::Null), reply(500, Value::Null), reply(429, Value::Null)]
        {
            assert!(matches!(read_charge(&unclear), Answer::Unknown { .. }));
        }
        // Adyen knows the key already, which says nothing about what became of the first request.
        for status in [400, 409, 422] {
            let known = reply(status, json!({ "errorCode": "704", "message": "request already processed or in progress" }));
            for answer in [read_charge(&known), read_refund(&known), trouble(&known)] {
                assert!(matches!(answer, Answer::Unknown { .. }), "{status}: {answer:?}");
            }
        }
        assert!(matches!(read_refund(&reply(422, json!({ "errorCode": "137" }))), Answer::Refund(RefundOutcome::Failed { .. })));
        assert!(matches!(read_charge(&Reply { status: 422, body: json!({ "errorCode": "14_030" }), retry: true }), Answer::Unknown { .. }));
        assert!(matches!(read_charge(&reply(401, json!({ "errorCode": "000" }))), Answer::Refused { .. }));
    }

    #[test]
    fn a_refusal_says_whom_it_is_about() {
        let about = |status, code: &str, retry| match read_charge(&Reply { status, body: json!({ "errorCode": code }), retry }) {
            Answer::Refused { about, .. } => Some(about),
            _ => None,
        };
        for (status, code) in [(401, "000"), (403, "010"), (403, "901"), (422, "107"), (403, "a new one")] {
            assert_eq!(about(status, code, false), Some(Whom::Club), "{code}");
            assert_eq!(about(status, code, true), None, "{code} for now");
        }
        for code in ["800", "803", "180"] {
            assert_eq!(about(422, code, false), Some(Whom::Payer), "{code}");
        }
        for code in ["905_3", "137", "702", "a new one", ""] {
            assert_eq!(about(422, code, false), Some(Whom::Odd), "{code}");
        }
        for (status, code) in [(422, "905"), (422, "905_1"), (403, "905_1")] {
            assert_eq!(about(status, code, false), Some(Whom::Kind), "{code}");
        }
        for status in [401, 403, 422] {
            assert_eq!(about(status, "704", false), None, "{status}");
        }
    }

    #[test]
    fn a_stored_method_is_read_with_its_last_day() {
        let v = json!({ "brand": "visa", "expiryMonth": "3", "expiryYear": "30", "id": "T1", "lastFour": "1111", "name": "VISA", "type": "scheme", "supportedRecurringProcessingModels": ["CardOnFile", "Subscription"] });
        assert_eq!(
            stored_method(&v),
            Some(Listed {
                token: "T1".into(),
                kind: "card".into(),
                label: "VISA ending 1111".into(),
                last_four: Some("1111".into()),
                expires_on: NaiveDate::from_ymd_opt(2030, 3, 31),
                recurring: true,
                same_account: None,
            })
        );
        let v = json!({ "id": "T2", "type": "ach", "supportedRecurringProcessingModels": ["CardOnFile"] });
        assert_eq!(stored_method(&v).map(|m| (m.kind, m.recurring)), Some(("bank".into(), false)));
    }

    #[test]
    fn a_live_account_only_leads_to_adyen() {
        let place = |v| Place::read(&v).map(|p| (p.checkout, p.devices));
        assert_eq!(place(json!({ "merchant_account": "A" })), Some(("https://checkout-test.adyen.com/v72".into(), "https://device-api-test.adyen.com".into())));
        assert_eq!(
            place(json!({ "merchant_account": "A", "environment": "live", "live_prefix": "1797a841fbb37ca7-Tidewater", "region": "us" })),
            Some(("https://1797a841fbb37ca7-Tidewater-checkout-live.adyenpayments.com/checkout/v72".into(), "https://device-api-live-us.adyen.com".into()))
        );
        for prefix in ["", "evil.example/", "a.b", "x@evil"] {
            assert_eq!(place(json!({ "merchant_account": "A", "environment": "live", "live_prefix": prefix })), None);
        }
    }

    #[test]
    fn a_bank_that_takes_a_debit_back_has_the_last_word() {
        let notice = |event: &str, method: &str| {
            about(
                &json!({ "eventCode": event, "pspReference": "D1", "originalReference": "R1", "paymentMethod": method, "amount": { "value": 100, "currency": "USD" }, "success": "true" }),
            )
        };
        let state = |a: About| match a {
            About::Dispute { state, provider_ref, .. } => (state, provider_ref),
            other => panic!("{other:?}"),
        };
        assert_eq!(state(notice("CHARGEBACK", "ach")), ("lost".into(), "D1".into()));
        assert_eq!(state(notice("CHARGEBACK", "visa")), ("open".into(), "D1".into()));
        assert_eq!(state(notice("CHARGEBACK_REVERSED", "visa")), ("back".into(), "D1".into()));
        assert_eq!(state(notice("ISSUER_RESPONSE_TIMEFRAME_EXPIRED", "visa")), ("won".into(), "D1".into()));
        assert_eq!(state(notice("CAPTURE_FAILED", "visa")), ("open".into(), "capture:R1".into()));
        assert_eq!(state(notice("CAPTURE", "visa")), ("won".into(), "capture:R1".into()));
        assert_eq!(state(notice("SECOND_CHARGEBACK", "visa")), ("lost".into(), "D1-second".into()));
        // No money has moved yet.
        assert!(matches!(notice("NOTIFICATION_OF_CHARGEBACK", "ach"), About::Warned { payment_ref, kind, .. } if payment_ref == "R1" && kind == "incoming"));
        assert!(matches!(notice("NOTIFICATION_OF_FRAUD", "visa"), About::Warned { kind, .. } if kind == "fraud_report"));
        // Adyen names the payment of a reversal only when the club has asked for it.
        let reversal = json!({ "eventCode": "CHARGEBACK_REVERSED", "pspReference": "D1", "paymentMethod": "visa", "amount": { "value": 100, "currency": "USD" }, "success": "true" });
        assert!(matches!(about(&reversal), About::Dispute { state, payment_ref, .. } if state == "back" && payment_ref == "D1"));
        let id = Uuid::now_v7();
        for (reference, means) in [(id.to_string(), id.to_string()), ("old-system-7".into(), "D1".into())] {
            let bare =
                json!({ "eventCode": "SECOND_CHARGEBACK", "pspReference": "D1", "merchantReference": reference, "paymentMethod": "visa", "success": "true" });
            assert!(matches!(about(&bare), About::Dispute { payment_ref, amount_minor: 0, .. } if payment_ref == means));
        }
        assert!(matches!(notice("CAPTURE_FAILED", "ach"), About::Charge { outcome: Outcome::Declined { code, .. }, .. } if code == "capture_failed"));
    }

    #[test]
    fn the_end_of_the_time_to_answer_is_no_taking() {
        let state = |event: &str, status: &str| {
            let item = json!({ "eventCode": event, "pspReference": "D1", "originalReference": "R1", "paymentMethod": "visa", "amount": { "value": 100, "currency": "USD" },
                "success": "true", "additionalData": { "disputeStatus": status } });
            let About::Dispute { state, .. } = about(&item) else { panic!("{event}") };
            state
        };
        for status in ["Undefended", "Lost", "Accepted"] {
            assert_eq!(state("DISPUTE_DEFENSE_PERIOD_ENDED", status), "ended");
        }
        assert_eq!(state("CHARGEBACK", "Undefended"), "open");
    }

    #[test]
    fn a_cancel_names_the_payment_it_stops() {
        let id = Uuid::now_v7();
        for event in ["CANCELLATION", "TECHNICAL_CANCEL"] {
            let item = json!({ "eventCode": event, "pspReference": "C1", "originalReference": "R1", "merchantReference": format!("cancel-{id}"), "paymentMethod": "visa",
                "amount": { "value": 100, "currency": "USD" }, "success": "true" });
            assert!(
                matches!(about(&item), About::Charge { reference: Some(r), provider_ref, outcome: Outcome::Declined { code, .. } } if r == id && provider_ref == "R1" && code == "cancelled")
            );
        }
    }

    #[test]
    fn the_reason_of_a_return_is_its_code_and_never_its_words() {
        let back = json!({ "eventCode": "CHARGEBACK", "pspReference": "D1", "originalReference": "R1", "paymentMethod": "ach", "amount": { "value": 100, "currency": "USD" }, "success": "true",
            "reason": "Duplicate Processing", "additionalData": { "chargebackReasonCode": "R10" } });
        assert!(matches!(about(&back), About::Dispute { code: Some(code), .. } if code == "R10"));
        let ask = json!({ "eventCode": "REQUEST_FOR_INFORMATION", "pspReference": "D1", "originalReference": "R1", "paymentMethod": "visa", "amount": { "value": 100, "currency": "USD" },
            "success": "true", "additionalData": { "rfiReasonCode": "28", "defensePeriodEndsAt": "2026-05-06T22:09:50+02:00" } });
        assert!(matches!(about(&ask), About::Warned { answer_by: Some(at), .. } if at.to_rfc3339() == "2026-05-06T20:09:50+00:00"));
        let disputed = |ends: &str| {
            json!({ "eventCode": "CHARGEBACK", "pspReference": "D1", "originalReference": "R1", "paymentMethod": "visa", "amount": { "value": 100, "currency": "USD" }, "success": "true",
                "additionalData": { "chargebackReasonCode": "10.4", "defensePeriodEndsAt": ends } })
        };
        assert!(
            matches!(about(&disputed("2026-05-06T22:09:50+02:00")), About::Dispute { answer_by: Some(at), .. } if at.to_rfc3339() == "2026-05-06T20:09:50+00:00")
        );
        assert!(matches!(about(&disputed("")), About::Dispute { answer_by: None, .. }));
        assert!(matches!(about(&back), About::Dispute { answer_by: None, .. }));
    }

    #[test]
    fn a_row_of_a_dispute_report_is_the_notice_of_it() {
        let read = |rows: &str| {
            let head = "Merchant Account,Record Type,Psp Reference,Dispute PSP Reference,Dispute Currency,Dispute Amount,Payment Currency,Payment Method,CB Reason Code,Status";
            disputes(format!("\u{feff}{head}\n{rows}").as_bytes(), "TidewaterCards")
        };
        let rows = read(
            "TidewaterCards,Chargeback,P1,D1,USD,129.00,USD,visa,10.4,\nTidewaterCards,Chargeback,P2,D2,USD,40.00,USD,ach,R10,\n\
             TidewaterCards,ChargebackReversed,P1,D1,USD,129.00,USD,visa,,Won\nTidewaterCards,SecondChargeback,P1,D1,EUR,120.00,USD,visa,,\n\
             TidewaterCards,InformationSupplied,P1,D1,USD,0.00,USD,visa,,\nTidewaterCards,SomethingNew,P1,D1,USD,0.00,USD,visa,,\n",
        )
        .unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "CHARGEBACK:D1:true",
                "CHARGEBACK:D2:true",
                "CHARGEBACK_REVERSED:D1:true",
                "SECOND_CHARGEBACK:D1:true",
                "INFORMATION_SUPPLIED:D1:true",
                "SomethingNew:D1:true"
            ]
        );
        let said: Vec<(&str, i64)> = rows
            .iter()
            .filter_map(|r| match &r.about {
                About::Dispute { state, amount_minor, .. } => Some((state.as_str(), *amount_minor)),
                _ => None,
            })
            .collect();
        assert_eq!(said, [("open", 12_900), ("lost", 4_000), ("won", 12_900), ("lost", 0), ("answered", 0)], "no amount in another currency");
        assert_eq!((&rows[5].about, rows[5].seen.payment_ref.as_deref()), (&About::Unknown, Some("P1")));
        assert!(read("AnotherAccount,Chargeback,P1,D1,USD,129.00,USD,visa,,\n").is_err());
        assert!(disputes(b"Merchant Account,Record Type\n", "TidewaterCards").is_err());
    }

    #[test]
    fn a_settlement_report_is_read_by_its_headings() {
        let report = "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Creation Date,TimeZone,Type,Modification Reference,Gross Currency,Gross Debit (GC),Gross Credit (GC),Exchange Rate,Net Currency,Net Debit (NC),Net Credit (NC),Commission (NC),Batch Number\n\
            T,TidewaterCards,R1,a,visa,2030-03-02 01:00:00,CET,Settled,M1,USD,,129.00,1,USD,,127.50,1.50,7\n\
            T,TidewaterCards,R2,b,visa,2030-03-02 01:00:00,CET,Refunded,F1,USD,29.00,,1,USD,29.10,,0.10,7\n\
            T,TidewaterCards,R3,c,visa,2030-03-02 01:00:00,CET,Chargeback,D1,USD,10.00,,1,USD,25.00,,,7\n\
            T,TidewaterCards,,,,2030-03-03 01:00:00,CET,Fee,x,USD,,,,USD,3.40,,,7\n\
            T,TidewaterCards,,,,2030-03-03 02:00:00,CET,MerchantPayout,x,USD,,,,USD,70.00,,,7\n";
        let payouts = settlement(report.as_bytes(), "TidewaterCards").unwrap();
        let [p] = payouts.as_slice() else { panic!() };
        assert_eq!((p.provider_ref.as_str(), p.net_minor, p.arrived_on), ("TidewaterCards-7", 7_000, NaiveDate::from_ymd_opt(2030, 3, 3).unwrap()));
        let lines: Vec<_> = p.lines.iter().map(|l| (l.kind.as_str(), l.provider_ref.as_deref(), l.gross_minor, l.fee_minor)).collect();
        assert_eq!(
            lines,
            [("payment", Some("R1"), 12_900, 150), ("refund", Some("F1"), -2_900, 10), ("dispute", Some("D1"), -1_000, 1_500), ("fee", None, -340, 0)]
        );
        assert_eq!(p.lines.iter().map(|l| l.gross_minor - l.fee_minor).sum::<i64>(), p.net_minor);
        assert!(settlement(report.as_bytes(), "AnotherAccount").is_err());

        let report = "Merchant Account,Psp Reference,Creation Date,Type,Modification Reference,Net Currency,Net Debit (NC),Net Credit (NC),Batch Number\n\
            TidewaterCards,R1,2030-04-02 01:00:00,CaptureFailed,M1,USD,129.00,,8\n\
            TidewaterCards,R2,2030-04-02 01:00:00,SettledReversed,M2,USD,129.00,,8\n\
            TidewaterCards,R3,2030-04-02 01:00:00,RefundFailed,F3,USD,,29.00,8\n\
            TidewaterCards,R4,2030-04-02 01:00:00,RefundNotCleared,F4,USD,,29.00,8\n\
            TidewaterCards,R5,2030-04-02 01:00:00,SomethingNew,X5,USD,,300.00,8\n\
            TidewaterCards,,2030-04-03 02:00:00,MerchantPayout,x,USD,100.00,,8\n";
        let payouts = settlement(report.as_bytes(), "TidewaterCards").unwrap();
        let lines: Vec<_> = payouts[0].lines.iter().map(|l| (l.kind.as_str(), l.provider_ref.as_deref(), l.gross_minor)).collect();
        assert_eq!(
            lines,
            [
                ("dispute", Some("capture:R1"), -12_900),
                ("dispute", Some("capture:R2"), -12_900),
                ("refund", Some("F3"), 2_900),
                ("other", Some("R4"), 2_900),
                ("other", Some("R5"), 30_000)
            ]
        );
    }
}
