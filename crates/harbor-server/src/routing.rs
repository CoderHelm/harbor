//! From something that happened to everything it sets off: messages, letters and webhooks.
//! Each step is saved before the next, so a stop anywhere carries on without doing a thing twice.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::app::{App, Work};
use crate::documents;
use crate::error::{Error, Result};
use crate::files::Put;
use crate::hosted::teams::allowance;
use crate::messages::kinds::About;
use crate::messages::{self, coaches, facts, prepare, together};
use crate::outside::{self, End, Outcome, Parcel, Way, sign};
use crate::schedule::uncovered;
use crate::webhooks;

/// Minutes to wait before each new try. After the last one it has failed.
const WAITS: [i64; 7] = [1, 5, 30, 120, 360, 720, 1440];
/// Something handed on this long ago with no word back is lost.
const LOST_MINUTES: i64 = 15;
const AT_ONCE: i64 = 40;
/// How long a store that does not answer is asked whether a message left.
const ASK_MINUTES: i64 = 60;
/// What Harbor writes into the mark of a message that it takes back.
const TAKEN_BACK: &[u8] = b"taken back";

/// An event some rule or webhook is waiting for. `$1` are those that some message is on for.
const WANTED: &str = "EXISTS (SELECT 1 FROM platform.webhook_endpoint w WHERE w.switched_off_at IS NULL AND (w.events = '{}' OR e.type = ANY(w.events)))
  OR e.type = ANY($1) OR EXISTS (SELECT 1 FROM documents.letter_rule l WHERE l.ended_at IS NULL AND split_part(l.event_type, ':', 1) = e.type)";

/// Links in a message are kept no longer than it takes to send it.
const CLEARED: &str = "body = CASE WHEN kind IN ('sign_code', 'sign_in_code') THEN 'The code is not shown.' ELSE regexp_replace(body, '(/[a-z]+)#\\S+', '\\1', 'g') END, html = NULL, stop_code = NULL";

/// Passes over what nobody waits for, and says whether anything is left to look at.
pub async fn anything_wanted(app: &App) -> Result<bool> {
    let kinds = prepare::live(&mut *app.pool.acquire().await?).await?;
    let mut events: Vec<String> = kinds.iter().filter(|k| k.on && !k.event.is_empty()).map(|k| k.event.clone()).collect();
    if kinds.iter().any(|k| k.on && k.about == About::Cover) {
        events.push(coaches::SETTLED.into());
    }
    if kinds.iter().any(|k| k.on && together::HELD.contains(&k.event.as_str())) {
        events.push(together::ENDED.into());
    }
    sqlx::query(crate::db::fixed(format!("UPDATE platform.outbox_event e SET routed_at = now() WHERE routed_at IS NULL AND NOT ({WANTED})")))
        .bind(events)
        .execute(&app.pool)
        .await?;
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.outbox_event WHERE routed_at IS NULL)").fetch_one(&app.pool).await?)
}

#[derive(FromRow)]
struct Happened {
    id: Uuid,
    #[sqlx(rename = "type")]
    kind: String,
    version: i32,
    occurred_at: DateTime<Utc>,
    subject_type: String,
    subject_id: Uuid,
    sequence: i32,
    actor: Value,
    data: Value,
}

/// Whether nothing may leave here: in a copy of the demo, and at a team that looks around among invented people.
async fn stays(app: &App) -> Result<bool> {
    Ok(app.place.is_some() || (app.team.is_some() && crate::demo::was_filled(&app.pool).await?))
}

/// Looks at every new event once, and sends what came of them.
pub async fn route(app: &App) -> Result<()> {
    each(app).await?;
    send(app).await
}

/// In a copy of the demo events become messages too, to be read there. None of them ever waits to go out.
pub async fn stay(app: &App) -> Result<()> {
    if uncovered::end_sets_left_open(app).await? | anything_wanted(app).await? {
        each(app).await?;
    }
    would_send(&mut *app.pool.acquire().await?).await
}

async fn each(app: &App) -> Result<()> {
    let copy = stays(app).await?;
    loop {
        let mut tx = app.pool.begin().await?;
        let event: Option<Happened> = sqlx::query_as(
            "SELECT id, type, version, occurred_at, subject_type, subject_id, sequence, actor, data FROM platform.outbox_event WHERE routed_at IS NULL ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(e) = event else { break };
        // One event that cannot be handled must not hold up all that follow.
        sqlx::query("SAVEPOINT one").execute(&mut *tx).await?;
        if let Err(problem) = Box::pin(sets_off(&mut tx, app, &e, copy)).await {
            tracing::error!(event = %e.id, kind = e.kind, error = %problem, "an event set nothing off");
            sqlx::query("ROLLBACK TO SAVEPOINT one").execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE platform.outbox_event SET routed_at = now() WHERE id = $1").bind(e.id).execute(&mut *tx).await?;
        if copy {
            would_send(&mut tx).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

async fn sets_off(tx: &mut PgConnection, app: &App, e: &Happened, copy: bool) -> Result<()> {
    let body = json!({
        "id": e.id, "type": e.kind, "version": e.version, "occurred_at": e.occurred_at, "subject": { "type": e.subject_type, "id": e.subject_id },
        "sequence": e.sequence, "actor": e.actor, "data": e.data,
    });
    if !copy {
        webhooks::line_up(tx, e.id, &e.kind, &body).await?;
    }
    let happened = facts::Happened {
        id: e.id,
        kind: e.kind.clone(),
        occurred_at: e.occurred_at,
        subject_type: e.subject_type.clone(),
        subject_id: e.subject_id,
        data: e.data.clone(),
    };
    prepare::prepare(tx, &happened).await?;
    // A letter about a letter would never end. A copy of the demo files none.
    if copy || e.kind == "letter.filed" {
        return Ok(());
    }
    let id_in = |name: &str| e.data[name].as_str().and_then(|v| Uuid::try_parse(v).ok());
    let membership = if e.subject_type == "membership" { Some(e.subject_id) } else { id_in("membership_id") };
    let club = id_in("club_id");
    let people: Vec<Uuid> = match (id_in("person_id"), membership) {
        (Some(person), _) => vec![person],
        (None, _) if e.subject_type == "person" => vec![e.subject_id],
        // A plan can cover a family, and each of them has a page of their own.
        (None, Some(id)) => {
            sqlx::query_scalar("SELECT DISTINCT person_id FROM memberships.membership_person WHERE membership_id = $1").bind(id).fetch_all(&mut *tx).await?
        }
        _ => vec![],
    };
    for person in people {
        documents::file_letters(tx, app, e.id, (&e.kind, e.data["to"].as_str()), person, membership, club).await?;
    }
    Ok(())
}

/// Sends everything that is due, and arranges to be woken for what is due later. One that fails stops no other,
/// and is told at the end.
pub async fn send(app: &App) -> Result<()> {
    match uncovered::end_sets_left_open(app).await {
        Ok(true) => each(app).await?,
        Ok(false) => {}
        Err(e) => tracing::error!(error = %e, "classes that were settled together could not be told yet"),
    }
    if stays(app).await? {
        return would_send(&mut *app.pool.acquire().await?).await;
    }
    look_for_the_lost(app).await?;
    loop {
        let mut tx = app.pool.begin().await?;
        let more = prepare::gather_kept(&mut tx).await?;
        tx.commit().await?;
        if !more {
            break;
        }
    }
    // What fails now is due again later, and later is not in this round.
    let until: DateTime<Utc> = sqlx::query_scalar("SELECT now()").fetch_one(&app.pool).await?;
    let mut failed: Option<Error> = None;
    loop {
        let mut parcels = messages_due(app, until).await?;
        parcels.extend(deliveries_due(app, until).await?);
        if parcels.is_empty() {
            break;
        }
        crate::billing::stops::here().await;
        // Many at once, so that one slow receiver does not hold up the others.
        let mut going = tokio::task::JoinSet::new();
        for (parcel, outbox) in parcels {
            let app = app.clone();
            going.spawn(async move { hand_over(&app, parcel, outbox).await });
        }
        while let Some(done) = going.join_next().await {
            let done = done.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}").into()));
            failed = failed.or(done.err());
        }
    }
    let next: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT min(at) FROM (SELECT CASE m.state WHEN 'sending' THEN greatest(m.sending_since + make_interval(mins => $1), now() + interval '5 minutes') ELSE m.due_at END AS at
             FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id WHERE m.state IN ('sending', 'kept') OR (m.state = 'waiting' AND (a.switched_on OR m.notice))
           UNION ALL SELECT CASE state WHEN 'waiting' THEN due_at ELSE sending_since + make_interval(mins => $1) END FROM platform.webhook_delivery WHERE state IN ('waiting', 'sending')
           UNION ALL SELECT touched_at + interval '5 minutes' FROM bookings.settling WHERE ended_at IS NULL) x",
    )
    .bind(LOST_MINUTES as i32)
    .fetch_one(&app.pool)
    .await?;
    if let Some(at) = next {
        app.wake(at).await?;
    }
    failed.map_or(Ok(()), Err)
}

/// Marks what a copy of the demo would have sent. No sender looks at this state.
async fn would_send(db: &mut PgConnection) -> Result<()> {
    sqlx::query(crate::db::fixed(format!(
        "UPDATE messages.message SET state = 'would_send', why = CASE state WHEN 'kept' THEN 'Nothing is sent from the demo. This one would go with others in the morning.' ELSE 'Nothing is sent from the demo.' END, {CLEARED}
         WHERE state IN ('waiting', 'kept')"
    )))
    .execute(db)
    .await?;
    Ok(())
}

/// Lets go of all that waits to be sent, in a database that was put back as it was: much of it was sent since.
/// A webhook that somebody misses can be sent again by hand.
pub(crate) async fn let_go(db: &mut PgConnection) -> Result<()> {
    sqlx::query(crate::db::fixed(format!(
        "UPDATE messages.message SET state = 'not_sent', why = 'It waited when everything here was put back as it was, and may have been sent since.', {CLEARED}
         WHERE state IN ('waiting', 'sending', 'kept')"
    )))
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE platform.webhook_delivery SET state = 'failed', finished_at = now() WHERE state IN ('waiting', 'sending')").execute(db).await?;
    Ok(())
}

/// What was taken to be sent and has no word. A message goes again only when it is certain that it never left:
/// whoever may have read it never gets it twice. A webhook may come twice, and says which event it is about.
async fn look_for_the_lost(app: &App) -> Result<()> {
    let lost: Vec<Lost> = sqlx::query_as(
        "SELECT m.id, m.tries, m.sending_since AS since, m.reference, a.kind = 'outbox' AS outbox FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id
         WHERE m.state = 'sending' AND m.sending_since < now() - make_interval(mins => $1) ORDER BY m.sending_since LIMIT 1000",
    )
    .bind(LOST_MINUTES as i32)
    .fetch_all(&app.pool)
    .await?;
    for l in lost {
        let left = match left(app, &l).await {
            Ok(left) => left,
            Err(e) => {
                tracing::warn!(message = %l.id, error = %e, "nobody can say yet whether a message left");
                // Our own folder can still tell later. Whoever reads the other place may have it by then.
                if l.outbox || Utc::now() - l.since < Duration::minutes(ASK_MINUTES) {
                    continue;
                }
                Left::Perhaps
            }
        };
        if left == Left::No {
            back(app, (l.id, l.tries, l.reference), true, false).await?;
            continue;
        }
        let (state, why) = if left == Left::Yes { ("sent", None) } else { ("unsure", Some("It was handed on, and no word came back.")) };
        sqlx::query(crate::db::fixed(format!(
            "UPDATE messages.message SET state = $4, why = $5, reference = NULL, sent_at = CASE WHEN $4 = 'sent' THEN now() END, {CLEARED} WHERE id = $1 AND tries = $2 AND reference IS NOT DISTINCT FROM $3 AND state = 'sending'"
        )))
        .bind(l.id)
        .bind(l.tries)
        .bind(&l.reference)
        .bind(state)
        .bind(why)
        .execute(&app.pool)
        .await?;
    }
    sqlx::query(
        "UPDATE platform.webhook_delivery SET state = 'waiting', due_at = now() WHERE state = 'sending' AND sending_since < now() - make_interval(mins => $1)",
    )
    .bind(LOST_MINUTES as i32)
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[derive(FromRow)]
struct Lost {
    id: Uuid,
    tries: i32,
    since: DateTime<Utc>,
    /// Which handing on it was. None where an older program began it.
    reference: Option<String>,
    outbox: bool,
}

#[derive(PartialEq)]
enum Left {
    Yes,
    No,
    Perhaps,
}

/// Whether a message left that was taken to be sent.
async fn left(app: &App, l: &Lost) -> anyhow::Result<Left> {
    if l.outbox {
        // On AWS nothing is ever written there.
        let there = app.work != Work::Queue && app.files.get(&format!("outbox/{}.json", l.id)).await?.is_some();
        return Ok(if there { Left::Yes } else { Left::No });
    }
    // Sent from here, it may have gone in the moment before. The marks of the function outside are deleted after 30 days.
    let began = l.reference.as_deref().and_then(|r| r.parse().ok()).filter(|_| !app.calls_out() && Utc::now() - l.since < Duration::days(14));
    let Some(began) = began else { return Ok(Left::Perhaps) };
    // That function sends nothing whose mark is there already. So once this one is stored, it never will.
    let mark = outside::mark(l.id, l.tries, began);
    let ours = app.files.put_new(&mark, TAKEN_BACK.into()).await? || app.files.get(&mark).await?.as_deref() == Some(TAKEN_BACK);
    Ok(if ours { Left::No } else { Left::Perhaps })
}

/// Lets something wait again that never left. That was no try, and no email of this day. The place it could not be
/// put is our own and soon mended, so it is asked again after a minute, and later every five.
async fn back(app: &App, (id, number, reference): (Uuid, i32, Option<String>), is_message: bool, later: bool) -> Result<()> {
    let due =
        if later { "now() + CASE WHEN now() - created_at < interval '5 minutes' THEN interval '1 minute' ELSE interval '5 minutes' END" } else { "now()" };
    let waits = format!("state = 'waiting', tries = tries - 1, sending_since = NULL, due_at = {due}");
    let (table, more, this) = if is_message {
        ("messages.message", ", reference = NULL", " AND reference IS NOT DISTINCT FROM $3")
    } else {
        ("platform.webhook_delivery", "", " AND $3::text IS NOT NULL")
    };
    let sql = format!("UPDATE {table} SET {waits}{more} WHERE id = $1 AND tries = $2 AND state = 'sending'{this}");
    sqlx::query(crate::db::fixed(sql)).bind(id).bind(number).bind(reference).execute(&app.pool).await?;
    Ok(())
}

/// Takes messages that are due. Each is marked as going out before it goes.
async fn messages_due(app: &App, until: DateTime<Utc>) -> Result<Vec<(Parcel, bool)>> {
    #[derive(FromRow)]
    struct Due {
        id: Uuid,
        person_id: Option<Uuid>,
        channel: String,
        address: String,
        subject: String,
        body: String,
        tries: i32,
        kind: String,
        settings: Value,
        html: Option<String>,
        news: bool,
        stop_code: Option<String>,
        holds: Option<Value>,
        barred: bool,
        notice: bool,
    }
    let mut tx = app.pool.begin().await?;
    let due: Vec<Due> = sqlx::query_as(
        "SELECT m.id, m.person_id, m.channel, m.address, m.subject, m.body, m.tries, a.kind, a.settings, m.html, m.news, m.stop_code, m.holds, m.has_link AND a.links_by IS NULL AS barred, m.notice FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id
         WHERE m.state = 'waiting' AND m.due_at <= $2 AND (a.switched_on OR m.notice) ORDER BY m.due_at LIMIT $1 FOR UPDATE OF m SKIP LOCKED",
    )
    .bind(AT_ONCE)
    .bind(until)
    .fetch_all(&mut *tx)
    .await?;
    let home = prepare::setup(&mut tx).await?.address;
    let mut left = left_today(app, &mut tx).await?;
    let mut out = Vec::new();
    for m in due {
        // Much can change while a message waits, so all of it is asked again.
        let why = if m.barred {
            Some("It holds a link, and this way may not carry links.".to_string())
        } else if !prepare::still(&mut tx, m.holds.as_ref()).await? {
            Some("It was no longer so when it was due.".into())
        } else if let Some(person) = m.person_id
            && !messages::agreed(&mut tx, person, &m.channel, if m.news { "news" } else { "service" }).await?
        {
            Some("They have not agreed to get these messages.".into())
        } else {
            messages::setup::stopped(&mut tx, &m.channel, &m.address).await?
        };
        if let Some(why) = why {
            sqlx::query(crate::db::fixed(format!("UPDATE messages.message SET state = 'not_sent', why = $2, {CLEARED} WHERE id = $1")))
                .bind(m.id)
                .bind(why)
                .execute(&mut *tx)
                .await?;
            continue;
        }
        if m.kind == "ses" && !m.notice {
            if left == 0 {
                sqlx::query("UPDATE messages.message SET due_at = now() + interval '1 hour' WHERE id = $1").bind(m.id).execute(&mut *tx).await?;
                continue;
            }
            left -= 1;
        }
        // It names this handing on until a word about it comes.
        let began: i64 =
            sqlx::query_scalar("UPDATE messages.message SET state = 'sending', sending_since = now(), tries = tries + 1, reference = (extract(epoch FROM now()) * 1000000)::bigint::text WHERE id = $1 RETURNING reference::bigint")
                .bind(m.id)
                .fetch_one(&mut *tx)
                .await?;
        let text = |name: &str| m.settings[name].as_str().unwrap_or_default().to_string();
        // Mailboxes show a button of their own for these two, and one press of it is enough.
        let stop: Vec<(String, String)> = match (&home, &m.stop_code) {
            (Some(home), Some(code)) if m.channel == "email" => vec![
                ("List-Unsubscribe".into(), format!("<{home}/v1/unsubscribe/{code}>")),
                ("List-Unsubscribe-Post".into(), "List-Unsubscribe=One-Click".into()),
            ],
            _ => vec![],
        };
        let way = if m.kind == "webhook" {
            let mut body = json!({ "id": m.id, "channel": m.channel, "to": m.address, "subject": m.subject, "text": m.body, "html": m.html });
            if !stop.is_empty() {
                body["headers"] = stop.iter().cloned().map(|(k, v)| (k, Value::String(v))).collect::<serde_json::Map<_, _>>().into();
            }
            let body = body.to_string();
            let at = Utc::now().timestamp();
            Way::Http { url: text("url"), headers: headers(m.id, sign(&[&text("secret")], at, &body)), body }
        } else {
            Way::Email { from: text("from"), to: m.address, subject: m.subject, text: m.body, html: m.html, headers: stop }
        };
        out.push((Parcel { id: m.id, number: m.tries + 1, is_message: true, began, way }, m.kind == "outbox"));
    }
    tx.commit().await?;
    Ok(out)
}

/// How many emails may still go today from the address that all teams of a server share. Its good name is
/// everybody's, so one team cannot use it up.
async fn left_today(app: &App, db: &mut PgConnection) -> Result<i64> {
    let Some(team) = &app.team else { return Ok(i64::MAX) };
    let went: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id WHERE a.kind = 'ses' AND m.sending_since > now() - interval '1 day'",
    )
    .fetch_one(db)
    .await?;
    Ok((allowance::of(team).emails_a_day - went).max(0))
}

fn headers(id: Uuid, signature: String) -> Vec<(String, String)> {
    vec![("Content-Type".into(), "application/json".into()), ("Harbor-Id".into(), id.to_string()), ("Harbor-Signature".into(), signature)]
}

async fn deliveries_due(app: &App, until: DateTime<Utc>) -> Result<Vec<(Parcel, bool)>> {
    #[derive(FromRow)]
    struct Due {
        id: Uuid,
        event_id: Uuid,
        body: String,
        tries: i32,
        url: String,
        secret: String,
        old_secret: Option<String>,
    }
    let mut tx = app.pool.begin().await?;
    let due: Vec<Due> = sqlx::query_as(
        "SELECT d.id, d.event_id, d.body, d.tries, e.url, e.secret, CASE WHEN e.old_secret_until > now() THEN e.old_secret END AS old_secret
         FROM platform.webhook_delivery d JOIN platform.webhook_endpoint e ON e.id = d.endpoint_id WHERE d.state = 'waiting' AND d.due_at <= $2 ORDER BY d.due_at, d.id LIMIT $1 FOR UPDATE OF d SKIP LOCKED",
    )
    .bind(AT_ONCE)
    .bind(until)
    .fetch_all(&mut *tx)
    .await?;
    let mut out = Vec::new();
    for d in due {
        sqlx::query("UPDATE platform.webhook_delivery SET state = 'sending', sending_since = now(), tries = tries + 1 WHERE id = $1")
            .bind(d.id)
            .execute(&mut *tx)
            .await?;
        let secrets: Vec<&str> = [Some(d.secret.as_str()), d.old_secret.as_deref()].into_iter().flatten().collect();
        let signature = sign(&secrets, Utc::now().timestamp(), &d.body);
        let way = Way::Http { url: d.url, headers: headers(d.event_id, signature), body: d.body };
        out.push((Parcel { id: d.id, number: d.tries + 1, is_message: false, began: Utc::now().timestamp_micros(), way }, false));
    }
    tx.commit().await?;
    Ok(out)
}

/// Sends a parcel from here, or leaves it for the function that can call out.
async fn hand_over(app: &App, parcel: Parcel, outbox: bool) -> Result<()> {
    let started = std::time::Instant::now();
    if outbox && app.work == Work::Queue {
        let why = "There is no way for email to leave Harbor yet. Add one under Messages.";
        return finish(app, &parcel.outcome(End::Never, None, Some(why.into()), None, started)).await;
    }
    if !outbox && app.calls_out() {
        return finish(app, &parcel.send().await).await;
    }
    let (key, file) = if outbox {
        (format!("outbox/{}.json", parcel.id), serde_json::to_vec_pretty(&parcel.way)?)
    } else {
        (format!("outgoing/{}-{}.json", parcel.id, parcel.number), serde_json::to_vec(&parcel)?)
    };
    match app.files.put_to_send(&key, file).await {
        // Word comes from the function outside.
        Put::Stored if !outbox => Ok(()),
        Put::Stored => finish(app, &parcel.outcome(End::Taken, None, None, None, started)).await,
        Put::Refused(e) => {
            back(app, (parcel.id, parcel.number, Some(parcel.began.to_string())), parcel.is_message, true).await?;
            Err(e.into())
        }
        Put::Unclear(e) => {
            // Outside, whoever has it says so, and look_for_the_lost asks about the rest.
            if outbox {
                let end = if app.files.get(&key).await?.is_some() { End::Taken } else { End::Unsure };
                finish(app, &parcel.outcome(end, None, None, None, started)).await?;
            }
            Err(e.into())
        }
    }
}

/// What the function outside writes down.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Word {
    Went(Outcome),
    /// Something came back about an address.
    Heard(messages::setup::MessageWord),
    Looked {
        adapter: Uuid,
        found: Vec<messages::records::SenderRecord>,
    },
    /// Which records of a domain are there.
    Seen {
        domain: Uuid,
        seen: std::collections::BTreeMap<String, String>,
    },
}

/// Looks up the records of a sender's domain, or asks the function that can.
pub async fn check_sender(app: &App, adapter: Uuid) -> Result<()> {
    let (domain, dkim, ses, signs) = messages::setup::sender(&mut *app.pool.acquire().await?, adapter).await?;
    if app.calls_out() {
        let found = messages::setup::look_up(domain, dkim, ses, signs).await;
        return messages::setup::save_check(app, adapter, &found).await;
    }
    app.files.put(&format!("outgoing/look-{adapter}.json"), serde_json::to_vec(&Lookup { adapter, domain, dkim, ses, signs, names: None })?).await?;
    Ok(())
}

/// The same for the records of a domain that Amazon SES waits for.
pub async fn look_for_records(app: &App, id: Uuid) -> Result<()> {
    let (domain, names) = messages::domains::wanted(&mut *app.pool.acquire().await?, id).await?;
    if app.calls_out() {
        return messages::domains::save_seen(app, id, &messages::domains::look_up(domain, names).await).await;
    }
    let ask = Lookup { adapter: id, domain, dkim: None, ses: true, signs: None, names: Some(names) };
    Ok(app.files.put(&format!("outgoing/look-{id}.json"), serde_json::to_vec(&ask)?).await?)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Lookup {
    pub adapter: Uuid,
    pub domain: String,
    pub dkim: Option<String>,
    pub ses: bool,
    #[serde(default)]
    pub signs: Option<bool>,
    /// The records of a domain, when it is about those and not about a sender.
    #[serde(default)]
    pub names: Option<Vec<String>>,
}

/// Reads what the function outside wrote.
pub async fn take_word(app: &App, word: Uuid) -> Result<()> {
    let key = format!("sent/{word}.json");
    // No file means this was read before.
    if let Some(bytes) = app.files.get(&key).await? {
        match serde_json::from_slice(&bytes)? {
            Word::Went(outcome) => finish(app, &outcome).await?,
            Word::Heard(word) => {
                messages::setup::heard(app, "email", &word).await?;
            }
            Word::Looked { adapter, found } => messages::setup::save_check(app, adapter, &found).await?,
            Word::Seen { domain, seen } => messages::domains::save_seen(app, domain, &seen).await?,
        }
        app.files.remove(&key).await?;
    }
    Ok(())
}

/// Writes down how a try ended. A late word about an earlier try changes nothing.
pub async fn finish(app: &App, o: &Outcome) -> Result<()> {
    let wait = usize::try_from(o.number - 1).ok().and_then(|n| WAITS.get(n));
    let next = wait.map(|m| Utc::now() + Duration::minutes(*m));
    if o.is_message {
        let (state, due) = match (o.end, next) {
            (End::Taken, _) => ("sent", None),
            (End::Unsure, _) => ("unsure", None),
            (End::Later, Some(at)) => ("waiting", Some(at)),
            _ => ("failed", None),
        };
        // Once it is sent, the link in it is no longer kept here.
        sqlx::query(
            "UPDATE messages.message SET state = $3, why = $4, reference = $5, due_at = coalesce($6, due_at), sent_at = CASE WHEN $3 = 'sent' THEN now() END,
               body = CASE WHEN $3 = 'waiting' THEN body WHEN kind IN ('sign_code', 'sign_in_code') THEN 'The code is not shown.' ELSE regexp_replace(body, '(/[a-z]+)#\\S+', '\\1', 'g') END, html = CASE WHEN $3 = 'waiting' THEN html END,
               stop_code = CASE WHEN $3 = 'waiting' THEN stop_code END WHERE id = $1 AND tries = $2 AND state IN ('sending', 'unsure')",
        )
        .bind(o.id)
        .bind(o.number)
        .bind(state)
        .bind(&o.problem)
        .bind(&o.reference)
        .bind(due)
        .execute(&app.pool)
        .await?;
        return Ok(());
    }
    let (state, due) = match (o.end, next) {
        (End::Taken, _) => ("delivered", None),
        // Even a refusal is tried again: a receiver is often mended within the day.
        (_, Some(at)) => ("waiting", Some(at)),
        _ => ("failed", None),
    };
    let mut tx = app.pool.begin().await?;
    let done = sqlx::query(
        "UPDATE platform.webhook_delivery SET state = $3, due_at = coalesce($4, due_at), finished_at = CASE WHEN $3 <> 'waiting' THEN now() END WHERE id = $1 AND tries = $2 AND state = 'sending'",
    )
    .bind(o.id)
    .bind(o.number)
    .bind(state)
    .bind(due)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() > 0 {
        sqlx::query("INSERT INTO platform.webhook_try (delivery_id, number, status, problem, took_ms) VALUES ($1, $2, $3, $4, $5)")
            .bind(o.id)
            .bind(o.number)
            .bind(o.status)
            .bind(&o.problem)
            .bind(o.took_ms)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
