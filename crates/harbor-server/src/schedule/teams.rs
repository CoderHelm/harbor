//! Leagues: teams with a captain and a roster, and games that are sessions like any other.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::programs::{self, NewEnrolment, Offering};
use super::sessions::{self, Make, Session};
use super::{By, Said, begin, event, filled, lock_schedule, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

#[derive(Serialize, Deserialize, ToSchema, Clone, Debug)]
pub struct Player {
    pub id: Uuid,
    pub person_id: Uuid,
    pub name: String,
    /// `invited`, `playing`, `declined` or `left`.
    pub state: String,
}

/// A team with its roster and how it stands. Teams come in the order of the table.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Team {
    pub id: Uuid,
    pub name: String,
    pub captain_id: Option<Uuid>,
    pub captain: Option<String>,
    #[schema(value_type = Vec<Player>)]
    pub players: sqlx::types::Json<Vec<Player>>,
    pub played: i64,
    pub won: i64,
    pub drawn: i64,
    pub lost: i64,
    pub scored: i64,
    pub conceded: i64,
    pub points: i64,
}

pub async fn of(db: &mut PgConnection, o: &Offering) -> Result<Vec<Team>> {
    Ok(sqlx::query_as(fixed(
        "WITH side AS (
           SELECT home_team_id AS team_id, home_score AS us, away_score AS them FROM bookings.session WHERE offering_id = $1 AND state <> 'cancelled' AND home_score IS NOT NULL
           UNION ALL SELECT away_team_id, away_score, home_score FROM bookings.session WHERE offering_id = $1 AND state <> 'cancelled' AND home_score IS NOT NULL),
         stands AS (SELECT team_id, count(*) AS played, count(*) FILTER (WHERE us > them) AS won, count(*) FILTER (WHERE us = them) AS drawn, count(*) FILTER (WHERE us < them) AS lost,
           sum(us)::bigint AS scored, sum(them)::bigint AS conceded FROM side GROUP BY team_id)
         SELECT t.id, t.name, t.captain_id, (SELECT first_name || ' ' || last_name FROM people.person WHERE id = t.captain_id) AS captain,
           coalesce((SELECT jsonb_agg(jsonb_build_object('id', m.id, 'person_id', p.id, 'name', p.first_name || ' ' || p.last_name, 'state', m.state)
             ORDER BY array_position(ARRAY['playing', 'invited', 'declined', 'left'], m.state), p.last_name, p.first_name)
             FROM bookings.team_member m JOIN people.person p ON p.id = m.person_id WHERE m.team_id = t.id AND p.merged_into IS NULL), '[]') AS players,
           coalesce(s.played, 0) AS played, coalesce(s.won, 0) AS won, coalesce(s.drawn, 0) AS drawn, coalesce(s.lost, 0) AS lost, coalesce(s.scored, 0) AS scored,
           coalesce(s.conceded, 0) AS conceded, coalesce(s.won * $2 + s.drawn * $3, 0) AS points
         FROM bookings.team t LEFT JOIN stands s ON s.team_id = t.id WHERE t.offering_id = $1
         ORDER BY points DESC, coalesce(s.scored, 0) - coalesce(s.conceded, 0) DESC, scored DESC, lower(t.name)"
            .into(),
    ))
    .bind(o.id)
    .bind(o.win_points)
    .bind(o.draw_points)
    .fetch_all(db)
    .await?)
}

async fn league(tx: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid, what: &str) -> Result<(Offering, i32)> {
    let o = programs::held(tx, id).await?;
    caller.need_of(permission, o.club_id, what)?;
    let size = o.team_size.ok_or_else(|| Error::conflict("This program has no teams. Give it a team size first."))?;
    Ok((o, size))
}

/// Every change to a team answers with the whole table, which is what a screen shows next.
async fn teams(tx: &mut PgConnection, o: &Offering, status: StatusCode) -> Result<Answer> {
    Answer::new(status, 1, &of(tx, o).await?)
}

/// Makes someone play for a team: enrolled in the league if they were not, and booked into the team's games.
async fn play(tx: &mut PgConnection, actor: &By, o: &Offering, size: i32, team: Uuid, person: Uuid) -> Result<()> {
    let (playing,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM bookings.team_member WHERE team_id = $1 AND state = 'playing'").bind(team).fetch_one(&mut *tx).await?;
    if playing >= i64::from(size) {
        return Err(Error::conflict(format!("The team is complete with {size} players.")));
    }
    sqlx::query(
        "INSERT INTO bookings.team_member (id, team_id, offering_id, person_id, state) VALUES ($1, $2, $3, $4, 'playing')
         ON CONFLICT (team_id, person_id) DO UPDATE SET state = 'playing', updated_at = now()",
    )
    .bind(Uuid::now_v7())
    .bind(team)
    .bind(o.id)
    .bind(person)
    .execute(&mut *tx)
    .await
    .said()?;
    let enrolled: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM bookings.enrolment WHERE offering_id = $1 AND person_id = $2 AND state = 'enrolled'")
        .bind(o.id)
        .bind(person)
        .fetch_optional(&mut *tx)
        .await?;
    match enrolled {
        Some((id,)) => programs::seat_person(tx, id).await,
        None => {
            let n = NewEnrolment { person_id: person, booked_by_id: None, part_ids: Vec::new(), or_wait: false, reason: None };
            programs::put_in(tx, actor, o, &n).await.map(|_| ())
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewTeam {
    pub name: String,
    pub captain_id: Option<Uuid>,
}

/// Add a team. Its captain plays in it.
#[utoipa::path(post, path = "/v1/programs/{id}/teams", operation_id = "addTeam", tag = "Programs", params(("id" = Uuid, Path)), request_body = NewTeam,
    responses((status = 201, body = [Team]), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_team(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewTeam>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    let name = filled("name", &body.name)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/programs/{id}/teams"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let (o, size) = league(tx, &caller, "bookings.write", id, "program").await?;
    if let Some(captain) = body.captain_id {
        body.captain_id = Some(people::seen(tx, &caller, "bookings.write", captain).await?);
    }
    let team = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.team (id, offering_id, name, captain_id) VALUES ($1, $2, $3, $4)")
        .bind(team)
        .bind(id)
        .bind(&name)
        .bind(body.captain_id)
        .execute(&mut **tx)
        .await
        .said()?;
    if let Some(captain) = body.captain_id {
        play(tx, &actor, &o, size, team, captain).await?;
    }
    audit(tx, &actor, "team.added", ("team", team), body.captain_id, None, Some(json!({ "name": name, "program": o.name }))).await?;
    event(tx, &actor, "team.created", ("team", team), 1, json!({ "offering_id": id })).await?;
    let answer = teams(tx, &o, StatusCode::CREATED).await?;
    change.finish(&app, answer).await
}

async fn team_of(tx: &mut PgConnection, caller: &Caller, team: Uuid, what: &str) -> Result<(Offering, i32, String)> {
    let row: Option<(Uuid, String)> = sqlx::query_as("SELECT offering_id, name FROM bookings.team WHERE id = $1").bind(team).fetch_optional(&mut *tx).await?;
    let (offering, name) = row.ok_or_else(|| Error::not_found("team"))?;
    let (o, size) = league(tx, caller, "bookings.write", offering, what).await?;
    Ok((o, size, name))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Invite {
    pub person_id: Uuid,
}

/// Invite someone to a team.
#[utoipa::path(post, path = "/v1/teams/{id}/invites", operation_id = "inviteToTeam", tag = "Programs", params(("id" = Uuid, Path)), request_body = Invite,
    responses((status = 201, body = [Team]), (status = 409, body = Problem)))]
pub async fn invite(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Invite>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(mut body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/teams/{id}/invites"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let (o, _, name) = team_of(tx, &caller, id, "team").await?;
    body.person_id = people::seen(tx, &caller, "bookings.write", body.person_id).await?;
    let invited: Option<(Uuid,)> = sqlx::query_as(
        "INSERT INTO bookings.team_member (id, team_id, offering_id, person_id, state) VALUES ($1, $2, $3, $4, 'invited')
         ON CONFLICT (team_id, person_id) DO UPDATE SET state = 'invited', updated_at = now() WHERE team_member.state IN ('declined', 'left') RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(o.id)
    .bind(body.person_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (invited,) = invited.ok_or_else(|| Error::conflict("They are already invited, or already play for this team."))?;
    audit(tx, &actor, "team.invited", ("team", id), Some(body.person_id), None, Some(json!({ "name": name }))).await?;
    event(tx, &actor, "team.invited", ("team", id), 1, json!({ "member_id": invited, "person_id": body.person_id })).await?;
    let answer = teams(tx, &o, StatusCode::CREATED).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct InviteAnswer {
    /// `playing`, `declined` or `left`.
    pub state: String,
}

/// Accept or decline an invitation, or leave a team.
#[utoipa::path(post, path = "/v1/team-members/{id}/answer", operation_id = "answerTeamInvite", tag = "Programs", params(("id" = Uuid, Path)), request_body = InviteAnswer,
    responses((status = 200, body = [Team]), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn answer_invite(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<InviteAnswer>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    if !["playing", "declined", "left"].contains(&body.state.as_str()) {
        return Err(Error::invalid("state", "Answer with playing, declined or left."));
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/team-members/{id}/answer"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let row: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT team_id, person_id FROM bookings.team_member WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    let (team, person) = row.ok_or_else(|| Error::not_found("team member"))?;
    let (o, size, name) = team_of(tx, &caller, team, "team member").await?;
    let (was,): (String,) = sqlx::query_as("SELECT state FROM bookings.team_member WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    match (was.as_str(), body.state.as_str()) {
        ("playing", "playing") => {}
        (_, "playing") => play(tx, &actor, &o, size, team, person).await?,
        (_, state) => {
            sqlx::query("UPDATE bookings.team_member SET state = $2, updated_at = now() WHERE id = $1").bind(id).bind(state).execute(&mut **tx).await?;
            let enrolled: Option<(Uuid,)> =
                sqlx::query_as("SELECT id FROM bookings.enrolment WHERE offering_id = $1 AND person_id = $2 AND state = 'enrolled'")
                    .bind(o.id)
                    .bind(person)
                    .fetch_optional(&mut **tx)
                    .await?;
            if let Some((enrolled,)) = enrolled {
                programs::unseat(tx, enrolled, Some(team)).await?;
            }
        }
    }
    audit(tx, &actor, &format!("team.{}", body.state), ("team", team), Some(person), None, Some(json!({ "name": name }))).await?;
    event(tx, &actor, &format!("team.{}", body.state), ("team", team), 1, json!({ "member_id": id, "person_id": person })).await?;
    let answer = teams(tx, &o, StatusCode::OK).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewGame {
    pub home_team_id: Uuid,
    pub away_team_id: Uuid,
    pub starts_local: String,
    pub space_id: Option<Uuid>,
    pub minutes: Option<i32>,
}

/// Put a game on the schedule. Both teams are booked into it.
#[utoipa::path(post, path = "/v1/programs/{id}/games", operation_id = "addGame", tag = "Programs", params(("id" = Uuid, Path)), request_body = NewGame,
    responses((status = 201, body = Session), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn add_game(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewGame>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    if body.home_team_id == body.away_team_id {
        return Err(Error::invalid("away_team_id", "A team cannot play itself."));
    }
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/programs/{id}/games"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let club = programs::offering(tx, id).await?.club_id;
    caller.need_of("schedule.write", club, "program")?;
    lock_schedule(tx, club).await?;
    let (o, _) = league(tx, &caller, "schedule.write", id, "program").await?;
    let names: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM bookings.team WHERE offering_id = $1").bind(id).fetch_all(&mut **tx).await?;
    let name =
        |field: &str, id: Uuid| names.iter().find(|t| t.0 == id).map(|t| t.1.clone()).ok_or_else(|| Error::invalid(field, "Choose a team of this league."));
    let title = format!("{} v {}", name("home_team_id", body.home_team_id)?, name("away_team_id", body.away_team_id)?);
    let site = site(tx, club).await?;
    let starts = time::moment(site.zone, time::read("starts_local", &body.starts_local)?);
    let make = Make {
        space_id: body.space_id,
        minutes: body.minutes,
        offering_id: Some(id),
        title: Some(title.clone()),
        teams: Some((body.home_team_id, body.away_team_id)),
        publish: o.state == "published",
        ..Make::new(o.activity_id, starts)
    };
    let game = sessions::make(tx, &actor, &site, &make).await?;
    audit(tx, &actor, "game.added", ("session", game), None, None, Some(json!({ "name": title, "starts_local": body.starts_local }))).await?;
    event(tx, &actor, "session.created", ("session", game), 1, json!({ "club_id": club, "offering_id": id })).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &sessions::one(tx, game).await?)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Score {
    pub home: i32,
    pub away: i32,
}

/// Record how a game ended.
#[utoipa::path(put, path = "/v1/games/{id}/score", operation_id = "setScore", tag = "Programs", params(("id" = Uuid, Path)), request_body = Score,
    responses((status = 200, body = Session), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn set_score(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Score>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    within("home", body.home, 0, 10_000)?;
    within("away", body.away, 0, 10_000)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/games/{id}/score"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    caller.need_of("bookings.write", sessions::one(tx, id).await?.club_id, "session")?;
    let s = sessions::held(tx, &actor, id).await?;
    if s.home_team_id.is_none() || s.state == "cancelled" {
        return Err(Error::conflict("This is not a game that was played."));
    }
    if s.starts_at > chrono::Utc::now() {
        return Err(Error::conflict("This game has not started yet."));
    }
    sqlx::query("UPDATE bookings.session SET home_score = $2, away_score = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(body.home)
        .bind(body.away)
        .execute(&mut **tx)
        .await?;
    let after = sessions::one(tx, id).await?;
    let before = s.home_score.map(|h| json!({ "home": h, "away": s.away_score }));
    audit(tx, &actor, "game.scored", ("session", id), None, before, Some(json!({ "name": s.name, "home": body.home, "away": body.away }))).await?;
    event(tx, &actor, "game.scored", ("session", id), after.version, json!({ "offering_id": s.offering_id, "home": body.home, "away": body.away })).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after)?;
    change.finish(&app, answer).await
}
