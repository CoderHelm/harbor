//! Hands saved events out as files. On AWS a function outside the database's
//! network picks each file up and puts its events on the bus.

use chrono::Utc;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::files::Files;

const BATCH: i64 = 500;

/// Every event this program makes. A message, a letter or a webhook can wait only for one of these.
pub const MADE: &[&str] = &[
    "account.blocked",
    "account.unblocked",
    "account.updated",
    "adapter.added",
    "adapter.changed",
    "address.allowed",
    "address.stopped",
    "app.added",
    "app.changed",
    "app.ended",
    "attachment.added",
    "attachment.cleared",
    "attachment.removed",
    "audit.broken",
    "bill.split",
    "bill.split_changed",
    "bill.split_ended",
    "bill.split_removed",
    "billing.nobody_charges",
    "billing.returns_high",
    "billing_by_itself.changed",
    "billing_by_itself.off",
    "billing_by_itself.on",
    "billing_by_itself.paused",
    "billing_by_itself.resumed",
    "billing_run.approved",
    "billing_run.dropped",
    "billing_run.far_below",
    "billing_run.finished",
    "billing_run.first_done",
    "billing_run.paused",
    "billing_run.resumed",
    "billing_run.started",
    "billing_run.stopped",
    "billing_run.trouble",
    "billing_run.waits",
    "billing_settings.updated",
    "booking.attendance_undone",
    "booking.attended",
    "booking.cancelled",
    "booking.fee_waived",
    "booking.made",
    "booking.missed",
    "booking.promoted",
    "booking.several_changed",
    "booking.session_changed",
    "booking.spot_changed",
    "booking.starts_soon",
    "booking.waiting",
    "card.added",
    "card.ended",
    "check_in_screens.changed",
    "club.added",
    "club.changed",
    "club_set.added",
    "club_set.changed",
    "club_set.removed",
    "company.added",
    "company.changed",
    "content.called_off",
    "content.in_effect",
    "content.published",
    "content.review_asked",
    "content.started",
    "cover.asked",
    "cover.settled",
    "cover.taken",
    "cover.withdrawn",
    "credit.explained",
    "credit.given",
    "credit_note.issued",
    "debt.message_due",
    "debt.needs_a_person",
    "debt.opened",
    "debt.promise_broken",
    "debt.promised",
    "deposit.recorded",
    "dispute.lost",
    "dispute.open",
    "dispute.won",
    "document.cleared",
    "document.recorded",
    "document.runs_out_soon",
    "document.signed",
    "document.taken_back",
    "drawer.closed",
    "drawer.opened",
    "enrolment.cancelled",
    "enrolment.made",
    "enrolment.promoted",
    "enrolment.starts_soon",
    "enrolment.waiting",
    "entry.let_in",
    "entry.refused",
    "entry.undone",
    "entry_rules.changed",
    "front.changed",
    "game.scored",
    "gift_card.sold",
    "gift_card.used",
    "guest.added",
    "guest.cancelled",
    "health_answers.cleared",
    "help.allowed",
    "help.ended",
    "hold.ended",
    "hold.placed",
    "household.changed",
    "image.added",
    "image.described",
    "import.finished",
    "import.held",
    "import.late",
    "instructor.created",
    "instructor.qualification_expiring",
    "instructor.updated",
    "invoice.credited",
    "invoice.installments_agreed",
    "invoice.issued",
    "item.added",
    "item.changed",
    "item.retired",
    "keep_rule.changed",
    "key.made",
    "key.revoked",
    "letter.filed",
    "letter_rule.added",
    "letter_rule.ended",
    "loan.given",
    "loan.returned",
    "machine.added",
    "machine.code_made",
    "machine.devices_changed",
    "machine.paired",
    "machine.switched_off",
    "members_look.changed",
    "membership.change_applied",
    "membership.change_made",
    "membership.change_passed_over",
    "membership.change_undone",
    "membership.changed",
    "membership.commitment_ends_soon",
    "membership.exception_answered",
    "membership.exception_waits",
    "membership.freeze_ends_soon",
    "membership.joined",
    "membership.month_billed",
    "membership.month_not_billed",
    "membership.price_changes_soon",
    "membership.state_changed",
    "message.tested",
    "message_kind.added",
    "message_kind.changed",
    "message_kind.ended",
    "message_rules.changed",
    "message_setup.changed",
    "message_text.called_off",
    "message_text.published",
    "method_links.made",
    "move.billing_compared",
    "move.closed",
    "move.gate_passed_over",
    "move.off_billing_confirmed",
    "move.rehearsed",
    "move.returned",
    "move.stands_still",
    "move.started",
    "move.switched",
    "notice.needs_a_person",
    "old_payment.decided",
    "old_payment.needs_a_person",
    "old_payment.questioned",
    "paper_approval.changed",
    "papers.forget_agreed",
    "papers.forget_asked",
    "papers.forget_stopped",
    "pattern.created",
    "pattern.ended",
    "pattern.extended",
    "pattern.updated",
    "pay_link.made",
    "pay_methods.changed",
    "payment.coming",
    "payment.declined",
    "payment.differs",
    "payment.found_there",
    "payment.let_go",
    "payment.needs_a_person",
    "payment.not_found_there",
    "payment.paid",
    "payment.paid_twice",
    "payment.pending",
    "payment.pending_long",
    "payment.questioned",
    "payment.refunded",
    "payment.still_needs_a_person",
    "payment.taken",
    "payment_failure.decided",
    "payment_method.added",
    "payment_method.chosen",
    "payment_method.ended",
    "payment_method.ends_soon",
    "payment_method.finished",
    "payment_method.new_details",
    "payment_method.removed",
    "payment_method.renewed",
    "payout.arrived",
    "person.birthday",
    "person.blocked",
    "person.consent_noted",
    "person.created",
    "person.level_passed",
    "person.merged",
    "person.note_added",
    "person.note_done",
    "person.photo_changed",
    "person.unblocked",
    "person.updated",
    "plan_access.changed",
    "point.added",
    "point.closed",
    "price_increase.committed",
    "price_increase.dropped",
    "price_increase.left_out",
    "price_increase.put_back",
    "program.published",
    "program.updated",
    "provider_account.refused",
    "provider_account.works_again",
    "proving.finished",
    "refund.failed",
    "region.added",
    "region.changed",
    "region.removed",
    "relationship.changed",
    "release.changed",
    "release.published",
    "release.started",
    "rental.approved",
    "rental.asked",
    "rental.cancelled",
    "rental.confirmed",
    "rental.contact_changed",
    "rental.date_cancelled",
    "rental.declined",
    "rental.held",
    "rental.hold_ended",
    "rental.hold_ends_soon",
    "rental.moved",
    "rental.withdrawn",
    "request.done",
    "request.refused",
    "requirement.added",
    "requirement.ended",
    "right_proof.noted",
    "role.added",
    "role.changed",
    "role.removed",
    "sale.made",
    "sale.returned",
    "season.created",
    "session.cancelled",
    "session.changed",
    "session.covered",
    "session.created",
    "session.published",
    "sign_in.group_rule_added",
    "sign_in.group_rule_removed",
    "sign_in.provider_added",
    "sign_in.provider_changed",
    "sign_in.rule_changed",
    "sign_in.settings_changed",
    "sign_link.finished",
    "sign_link.made",
    "sign_link.waiting",
    "signing_rule.changed",
    "space.freed",
    "space.held",
    "space.updated",
    "staff.changed",
    "staff.day_began",
    "staff.invited",
    "staff.off",
    "staff.on",
    "stored_file.read",
    "team.created",
    "team.declined",
    "team.invited",
    "team.left",
    "team.playing",
    "template.added",
    "template.approval_asked",
    "template.approved",
    "template.called_off",
    "template.draft_saved",
    "template.published",
    "template.retired",
    "template.sent_back",
    "webhook.added",
    "webhook.changed",
    "webhook.secret_changed",
    "write_off.approved",
    "write_off.asked",
    "write_off.refused",
];

/// Writes out every event not yet handed on. Safe to run twice and at the same time. On a
/// server with many teams each event says whose it is.
pub async fn publish(pool: &PgPool, files: &Files, team: Option<Uuid>) -> anyhow::Result<usize> {
    let mut total = 0;
    loop {
        let mut tx = pool.begin().await?;
        let rows = sqlx::query(
            "SELECT id, occurred_at, type, version, subject_type, subject_id, sequence, actor, data
             FROM platform.outbox_event WHERE published_at IS NULL ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED",
        )
        .bind(BATCH)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(total);
        }
        let mut lines = String::new();
        let mut ids: Vec<Uuid> = Vec::with_capacity(rows.len());
        for r in &rows {
            let id: Uuid = r.get("id");
            let mut event = json!({
                "id": id,
                "type": r.get::<String, _>("type"),
                "version": r.get::<i32, _>("version"),
                "occurred_at": r.get::<chrono::DateTime<Utc>, _>("occurred_at"),
                "subject": { "type": r.get::<String, _>("subject_type"), "id": r.get::<Uuid, _>("subject_id") },
                "sequence": r.get::<i32, _>("sequence"),
                "actor": r.get::<Value, _>("actor"),
                "data": r.get::<Value, _>("data"),
            });
            if let Some(team) = team {
                event["team"] = json!(team);
            }
            lines.push_str(&event.to_string());
            lines.push('\n');
            ids.push(id);
        }
        let key = format!("events/{}/{}.ndjson", Utc::now().format("%Y/%m/%d/%H"), Uuid::now_v7());
        // Stored before it is marked, so a stop in between sends events twice and never loses one.
        files.put(&key, lines.into_bytes()).await?;
        sqlx::query("UPDATE platform.outbox_event SET published_at = now() WHERE id = ANY($1)").bind(&ids).execute(&mut *tx).await?;
        tx.commit().await?;
        total += ids.len();
    }
}

/// The team a file of events belongs to, from its place in the store. Every event in it has to say
/// the same, or none of them is handed on.
pub fn of_team(key: &str, event: &Value) -> anyhow::Result<Option<Uuid>> {
    let place = key.strip_prefix("events/").and_then(|k| k.split('/').next()).and_then(|p| Uuid::parse_str(p).ok());
    let said = event.get("team").map(|t| serde_json::from_value::<Uuid>(t.clone())).transpose()?;
    anyhow::ensure!(place == said, "an event is in the wrong place");
    Ok(place)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;

    fn sources(folder: &Path, out: &mut String) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("kinds.rs")
                && !path.ends_with("events.rs")
                && !path.ends_with("demo_desk.rs")
            {
                out.push_str(&std::fs::read_to_string(&path).unwrap());
            }
        }
    }

    /// The first word in quotes that looks like the name of an event, after each call that makes one.
    fn made(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for call in text.split("event(").skip(1).chain(text.split("tell(").skip(1)) {
            let head = call.split(".await").next().unwrap_or_default();
            if head.split('"').next().unwrap_or_default().contains(['{', ';']) {
                continue;
            }
            for word in head.split('"').skip(1).step_by(2) {
                let named = word.split('.').count() == 2
                    && word.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == '.')
                    && !word.starts_with('.')
                    && !word.ends_with('.');
                if named {
                    out.insert(word.to_string());
                    break;
                }
            }
        }
        out
    }

    #[test]
    fn the_list_of_events_is_what_the_program_makes() {
        let mut text = String::new();
        sources(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut text);
        let listed: BTreeSet<String> = MADE.iter().map(|e| (*e).to_string()).collect();
        assert_eq!(listed.len(), MADE.len(), "an event is listed twice");
        let missing: Vec<_> = made(&text).difference(&listed).cloned().collect();
        assert_eq!(missing, Vec::<String>::new(), "made, and not in the list");
        // Some names are put together from two parts, such as the state a rental was given.
        let gone: Vec<_> =
            listed.iter().filter(|e| !text.contains(&format!("\"{e}\"")) && !text.contains(&format!("\"{}.{{", e.split('.').next().unwrap()))).collect();
        assert_eq!(gone, Vec::<&String>::new(), "in the list, and never made");
    }

    #[test]
    fn an_event_is_only_handed_on_from_where_its_team_keeps_them() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (mine, nobodys) = (json!({ "team": a }), json!({}));
        assert_eq!(of_team(&format!("events/{a}/2026/01/01/00/x.ndjson"), &mine).unwrap(), Some(a));
        assert_eq!(of_team("events/2026/01/01/00/x.ndjson", &nobodys).unwrap(), None);
        assert!(of_team(&format!("events/{b}/2026/01/01/00/x.ndjson"), &mine).is_err());
        assert!(of_team("events/2026/01/01/00/x.ndjson", &mine).is_err());
        assert!(of_team(&format!("events/{a}/2026/01/01/00/x.ndjson"), &nobodys).is_err());
    }
}
