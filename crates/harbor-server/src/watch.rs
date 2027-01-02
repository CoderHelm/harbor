//! What nobody would notice by themselves: work that should have been done by now and was not. It is
//! written to the log with the field `alarm`, and on AWS somebody gets an email. docs/alarms.md says what to do.

use axum::http::StatusCode;
use serde_json::json;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};

use crate::app::App;
use crate::error::Result;
use crate::{memberships, zones};

/// Looks once an hour, after the regular work. It only reads, and a failure stops nothing.
pub async fn look(app: &App) {
    match overdue(app).await {
        Ok(found) => {
            for (what, how_many) in found {
                tracing::error!(alarm = what, how_many, team = ?app.team_id(), "work that should be done is not");
            }
        }
        Err(e) => tracing::error!(error = %e, "nobody could look for overdue work"),
    }
}

/// What is overdue, and how much of it. Every line is about work that is done within minutes when all is well.
pub async fn overdue(app: &App) -> Result<Vec<(&'static str, i64)>> {
    let here = memberships::run_here(&mut *app.pool.acquire().await?).await?;
    let mut asked = vec![
        // One that waits for an answer of the payment provider may take days, so only what Harbor has to do itself counts, and only from
        // the time on at which Harbor was there to see it.
        (
            "billing_stopped",
            "SELECT (SELECT count(*) FROM billing.payout_report WHERE read_at IS NULL AND arrived_at < now() - interval '2 hours') + (SELECT count(*) FROM billing.put_back WHERE resumed_at IS NULL) + count(*)
             FROM billing.run r WHERE (r.by_itself AND r.told_at IS NOT NULL AND r.state IN ('ready', 'paused'))
               OR NOT billing.is_put_back() AND r.updated_at < now() - interval '2 hours' AND NOT EXISTS (SELECT 1 FROM billing.run_work WHERE run_id = r.id AND still_since > now() - interval '105 minutes') AND (r.state = 'previewing' OR (r.state = 'running'
               AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced'))
               AND NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND updated_at > now() - interval '2 hours')))"
                .to_owned(),
        ),
        // A run in which nothing has happened for an hour, although nobody told it to wait. Whoever is at it hangs. After two hours it counts as stopped.
        (
            "billing_waits",
            "SELECT count(*) FROM billing.run r WHERE r.state = 'running' AND NOT billing.is_put_back() AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced'))
               AND greatest(r.updated_at, (SELECT max(updated_at) FROM billing.run_item WHERE run_id = r.id)) BETWEEN now() - interval '2 hours' AND now() - interval '1 hour'
               AND NOT EXISTS (SELECT 1 FROM billing.run_work WHERE run_id = r.id AND (next_at > now() - interval '10 minutes' OR still_since > now() - interval '45 minutes'))"
                .to_owned(),
        ),
        // Nobody at these clubs is charged until a person says that the provider accepts them again.
        (
            "charging_refused",
            "SELECT count(DISTINCT o.club_id) FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id WHERE r.ended_at IS NULL AND o.state = 'on'"
                .to_owned(),
        ),
        (
            "memberships_late",
            format!(
                "SELECT count(*) FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id
                 WHERE m.state <> 'ended' AND m.next_on < platform.local(now(), c.zone_moments, c.zone_offsets)::date AND {here}"
            ),
        ),
    ];
    // This one waits for a person.
    asked.push(("dispute_without_end", format!("SELECT count(*) FROM {} e", crate::billing::failures::NO_END)));
    // Three tries came to nothing, and only a person begins it again.
    asked.push(("stands_still", "SELECT count(*) FROM platform.job_try WHERE given_up_at IS NOT NULL".to_owned()));
    // A visitor's copy of the demo hands no events on.
    if app.place.is_none() {
        asked.push((
            "events_late",
            "SELECT count(*) FROM platform.outbox_event WHERE published_at IS NULL AND occurred_at < now() - interval '2 hours'".to_owned(),
        ));
    }
    let mut found = Vec::new();
    let unsure = zones::unsure(&mut *app.pool.acquire().await?).await?;
    if !unsure.is_empty() {
        found.push((zones::UNSURE, unsure.len() as i64));
    }
    for (what, sql) in asked {
        let how_many: i64 = sqlx::query_scalar(crate::db::fixed(sql)).fetch_one(&app.pool).await?;
        if how_many > 0 {
            found.push((what, how_many));
        }
    }
    Ok(found)
}

/// The one that has an email of its own. infra/lib/alarms.mjs knows it by this name.
const BILLING: &str = "billing_work";

/// Counts every line of the log that carries `alarm`. CloudWatch reads the count out of the function's own
/// output, so this needs no permission. A server with many teams counts them in its log groups instead.
pub struct Count<F> {
    pub install: String,
    pub say: F,
}

impl<S: tracing::Subscriber, F: Fn(String) + 'static> Layer<S> for Count<F> {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut seen = Seen(None);
        event.record(&mut seen);
        let Some(what) = seen.0 else { return };
        (self.say)(one(&self.install, if what == BILLING { BILLING } else { "alarms" }, &what));
    }
}

/// The line that counts one of something, as CloudWatch reads it.
fn one(install: &str, name: &str, what: &str) -> String {
    let mut line = json!({
        "_aws": {
            "Timestamp": chrono::Utc::now().timestamp_millis(),
            "CloudWatchMetrics": [{ "Namespace": install, "Dimensions": [[]], "Metrics": [{ "Name": name, "Unit": "Count" }] }],
        },
        "what": what,
    });
    line[name] = json!(1);
    line.to_string()
}

/// The line that counts an answer of 500 or more that Harbor gave itself. The alarm that takes an update back needs
/// it, because the gateway's own number may hold requests that never reached Harbor. An answer that says only that the
/// current system of a club is not there is counted apart, and that alarm leaves it out.
pub fn failed(install: &str, status: StatusCode, not_here: bool) -> Option<String> {
    status.is_server_error().then(|| one(install, if not_here { "not_here" } else { "failed" }, status.as_str()))
}

struct Seen(Option<String>);

impl Visit for Seen {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "alarm" {
            self.0 = Some(value.to_owned());
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::Value;
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    #[test]
    fn only_a_line_that_carries_an_alarm_is_counted() {
        let said = Arc::new(Mutex::new(Vec::new()));
        let to = said.clone();
        let count =
            Count { install: "harbor-tidewater".into(), say: move |line: String| to.lock().unwrap().push(serde_json::from_str::<Value>(&line).unwrap()) };
        tracing::subscriber::with_default(tracing_subscriber::registry().with(count), || {
            tracing::error!(error = "a file was lost", "a job failed");
            tracing::error!(alarm = "events_late", how_many = 3, "work that should be done is not");
            tracing::error!(alarm = "billing_work", part = "debts", "part of the hourly billing work failed");
        });
        let said = said.lock().unwrap();
        let counted: Vec<_> = said.iter().map(|l| (&l["what"], &l["_aws"]["CloudWatchMetrics"][0])).collect();
        let of = |name: &str| json!({ "Namespace": "harbor-tidewater", "Dimensions": [[]], "Metrics": [{ "Name": name, "Unit": "Count" }] });
        assert_eq!(counted, [(&json!("events_late"), &of("alarms")), (&json!("billing_work"), &of("billing_work"))]);
        assert_eq!((&said[0]["alarms"], &said[1]["billing_work"]), (&json!(1), &json!(1)));
    }

    #[test]
    fn only_an_answer_that_says_harbor_failed_is_counted() {
        for fine in [200, 304, 403, 409, 429] {
            assert_eq!(failed("harbor-tidewater", StatusCode::from_u16(fine).unwrap(), false), None);
        }
        for wrong in [500, 503] {
            let line: Value = serde_json::from_str(&failed("harbor-tidewater", StatusCode::from_u16(wrong).unwrap(), false).unwrap()).unwrap();
            assert_eq!((&line["failed"], &line["what"]), (&json!(1), &json!(wrong.to_string())));
            assert_eq!(
                line["_aws"]["CloudWatchMetrics"][0],
                json!({ "Namespace": "harbor-tidewater", "Dimensions": [[]], "Metrics": [{ "Name": "failed", "Unit": "Count" }] })
            );
        }
    }

    #[test]
    fn another_system_that_is_not_there_is_counted_apart() {
        let line: Value = serde_json::from_str(&failed("harbor-tidewater", StatusCode::SERVICE_UNAVAILABLE, true).unwrap()).unwrap();
        assert_eq!((&line["not_here"], line.get("failed")), (&json!(1), None));
    }
}
