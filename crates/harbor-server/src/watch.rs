//! What nobody would notice by themselves: work that should have been done by now and was not. It is
//! written to the log with the field `alarm`, and on AWS somebody gets an email. docs/alarms.md says what to do.

use serde_json::json;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer};

use crate::app::App;
use crate::error::Result;
use crate::memberships::store;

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
    let here = store::run_here(&mut *app.pool.acquire().await?).await?;
    let mut asked = vec![
        // One that waits for an answer of the payment provider may take days, so only what Harbor has to do itself counts.
        (
            "billing_stopped",
            "SELECT count(*) FROM billing.run r WHERE r.updated_at < now() - interval '2 hours' AND (r.state = 'previewing' OR (r.state = 'running'
               AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced'))
               AND NOT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND updated_at > now() - interval '2 hours')))"
                .to_owned(),
        ),
        (
            "memberships_late",
            format!(
                "SELECT count(*) FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id
                 WHERE m.state <> 'ended' AND m.next_on < (now() AT TIME ZONE c.time_zone)::date AND {here}"
            ),
        ),
    ];
    // A visitor's copy of the demo hands no events on.
    if app.place.is_none() {
        asked.push((
            "events_late",
            "SELECT count(*) FROM platform.outbox_event WHERE published_at IS NULL AND occurred_at < now() - interval '2 hours'".to_owned(),
        ));
    }
    let mut found = Vec::new();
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
        let name = if what == BILLING { BILLING } else { "alarms" };
        let mut line = json!({
            "_aws": {
                "Timestamp": chrono::Utc::now().timestamp_millis(),
                "CloudWatchMetrics": [{ "Namespace": self.install, "Dimensions": [[]], "Metrics": [{ "Name": name, "Unit": "Count" }] }],
            },
            "what": what,
        });
        line[name] = json!(1);
        (self.say)(line.to_string());
    }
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
}
