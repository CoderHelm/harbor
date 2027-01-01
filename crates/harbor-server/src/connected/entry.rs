//! What a member's app shows at the door: a code to draw, and a pass for the codes a phone makes itself. The code is from
//! the club's current system while that decides who comes in, and from Harbor after that.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, TimeDelta, Utc};
use harbor_core::acting::{Ask, Drawn, Ended, Word};
use harbor_core::phone_code::{HARBORS_NEW_EVERY, write_harbors};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use tokio::task::JoinSet;
use utoipa::ToSchema;
use uuid::Uuid;

use super::mine::refused;
use super::pass::{self, Holder};
use super::{About, Link, Way, their_id, way_now, wire};
use crate::access::signing;
use crate::app::App;
use crate::developer::door::Member;
use crate::developer::me::acts_for;
use crate::error::{Error, Problem, Result};

/// Somebody stands at the door and looks at their phone.
const WAIT: Duration = Duration::from_secs(3);
/// More than a family has. It keeps one request from taking every place of a connection.
const MOST: usize = 8;

#[derive(Debug, Deserialize, ToSchema)]
pub struct EntryAsk {
    pub club_id: Uuid,
    /// Take the entry code from the phone that has it now. Ask the member first.
    #[serde(default)]
    pub move_here: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct EntryCards {
    pub club_id: Uuid,
    /// The member first, then each child they may book for.
    pub cards: Vec<EntryCard>,
}

/// Draw `code` as it is and ask again at `good_until`. A phone that signs its own codes with `pass` works without a network too.
#[derive(Debug, Serialize, ToSchema)]
pub struct EntryCard {
    pub person_id: Uuid,
    /// Empty when this sign-in is tied to no key, since such an app can sign no codes.
    pub pass: Option<EntryPass>,
    /// From the club's current system or from Harbor, whichever decides at the door.
    pub code: MemberEntryCode,
}

/// It names nobody and opens nothing without the key of this phone.
#[derive(Debug, Serialize, ToSchema)]
pub struct EntryPass {
    pub id: Uuid,
    /// Ask again before then. Each request makes it longer.
    pub good_until: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MemberEntryCode {
    pub text: String,
    /// `qr` or `code_128`.
    pub drawn: String,
    /// Ask again then. Empty when the current system does not say.
    pub good_until: Option<DateTime<Utc>>,
}

/// The way to the system that gives this person's code, when that is not Harbor.
async fn giver(db: &mut PgConnection, club: Uuid, person: Uuid) -> Result<Option<Box<Link>>> {
    match way_now(db, About { club, area: "access", person: Some(person), activity: None }).await {
        Ok(Way::There(link)) => Ok(link.connector.about().gives_codes.then_some(link)),
        Ok(Way::Here) => Ok(None),
        // Harbor has no say at the doors of this club.
        Err(Error::Told(_)) => Err(refused("")),
        Err(broken) => Err(broken),
    }
}

/// The codes for the door, for the member and their children. Ask again when the member opens the card.
#[utoipa::path(post, path = "/v1/me/entry-cards", operation_id = "readMyEntryCards", tag = "Me", request_body = EntryAsk,
    responses((status = 200, body = EntryCards), (status = 401, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn cards(State(app): State<App>, me: Member, Json(body): Json<EntryAsk>) -> Result<Response> {
    me.asks("entry")?;
    let club = body.club_id;
    me.site.shows(club)?;
    // The answer opens doors, so it is not kept for a repeat. The same request again gives the same passes.
    let mut tx = app.pool.begin().await?;
    let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.club WHERE id = $1)").bind(club).fetch_one(&mut *tx).await?;
    if !known {
        return Err(Error::not_found("club"));
    }
    let people = acts_for(&mut tx, &me, "book_for").await?;
    let mut givers = Vec::new();
    for person in people.iter().take(MOST) {
        if let Some(link) = giver(&mut tx, club, *person).await?
            && let Some(theirs) = their_id(&mut tx, &link.source, "people", *person).await?
        {
            givers.push((*person, link, theirs));
        }
    }
    let by = Holder { person: me.id, session: me.session };
    let passes = pass::keep(&mut tx, &me.actor(), by, &people, body.move_here).await?;
    let ids: Vec<Uuid> = passes.iter().map(|(_, pass)| *pass).collect();
    let good: Vec<(Uuid, Uuid, DateTime<Utc>)> =
        sqlx::query_as("SELECT person_id, id, until FROM access.live_pass WHERE id = ANY ($1) ORDER BY array_position($2::uuid[], person_id)")
            .bind(&ids)
            .bind(&people)
            .fetch_all(&mut *tx)
            .await?;
    let tied: bool = sqlx::query_scalar("SELECT key_point IS NOT NULL FROM members.session WHERE id = $1").bind(me.session).fetch_one(&mut *tx).await?;
    let key = signing(&mut tx).await?.pair;
    tx.commit().await?;
    app.publish().await;

    let mut asking = JoinSet::new();
    for (person, link, theirs) in givers {
        let app = app.clone();
        asking.spawn(async move { (person, wire::ask(&app, &link, &Ask::CodeFor { person: theirs }, WAIT).await) });
    }
    let mut codes = Vec::new();
    while let Some(asked) = asking.join_next().await {
        match asked.map_err(anyhow::Error::from)? {
            (person, Ended::Said(Word::Code { text, drawn, good_until })) => codes.push((person, text, drawn, good_until)),
            // What it said is for the log of the club. The code itself is in no log.
            (_, Ended::NotReached(why) | Ended::NotKnown(why) | Ended::Said(Word::Unclear(why))) => tracing::warn!(club = %club, why, "no entry code came"),
            _ => {}
        }
    }
    let now = Utc::now();
    let cards: Vec<EntryCard> = good
        .iter()
        .map(|(person, pass, until)| {
            let theirs = codes.iter().find(|c| c.0 == *person).map(|(_, text, drawn, good_until)| MemberEntryCode {
                text: text.clone(),
                drawn: if *drawn == Drawn::Qr { "qr" } else { "code_128" }.into(),
                good_until: *good_until,
            });
            // Without an answer from there Harbor's own code still works at Harbor's readers.
            let code = theirs.unwrap_or_else(|| MemberEntryCode {
                text: write_harbors(&key, *pass, now),
                drawn: "qr".into(),
                good_until: Some(now + TimeDelta::seconds(HARBORS_NEW_EVERY)),
            });
            EntryCard { person_id: *person, pass: tied.then_some(EntryPass { id: *pass, good_until: *until }), code }
        })
        .collect();
    Ok(([(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))], Json(EntryCards { club_id: club, cards })).into_response())
}
