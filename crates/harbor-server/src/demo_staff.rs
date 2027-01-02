//! Invented staff for the Tidewater demo. None of them is an administrator: whoever opens the
//! demo with the first link is.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth;
use crate::error::Result;

/// Name, address, last seen so many hours ago, and roles with the clubs they are for, counted from the first.
type Person = (&'static str, &'static str, Option<i32>, &'static [(&'static str, Option<&'static [usize]>)]);

const STAFF: &[Person] = &[
    ("Maya Lund", "maya.lund", Some(1), &[("Club manager", Some(&[1]))]),
    ("Nora Whitfield", "nora.whitfield", Some(2), &[("Club manager", Some(&[1, 2, 3]))]),
    ("Omar Dahl", "omar.dahl", Some(3), &[("Front desk", Some(&[0])), ("Club manager", Some(&[1]))]),
    ("Bartholomew Featherstonehaugh", "bartholomew.featherstonehaugh", Some(20), &[("Schedule manager", None)]),
    ("Jo Ek", "jo.ek", Some(27), &[("Front desk", Some(&[1]))]),
    ("Ines Duarte", "ines.duarte", Some(50), &[("Finance", None)]),
    ("Kofi Mensah", "kofi.mensah", Some(74), &[("Content editor", None)]),
    ("Petra Novak", "petra.novak", Some(170), &[("Content approver", None), ("Read only", None)]),
    ("Sam Okafor", "sam.okafor", None, &[("Member services", Some(&[1]))]),
    ("Lena Brandt", "lena.brandt", Some(5), &[]),
    ("Priya Santoro", "priya.santoro", Some(9), &[("Coach", Some(&[1]))]),
];

/// Loads them once. Staff who are already there are left alone.
pub async fn load(pool: &PgPool) -> Result<()> {
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club WHERE state <> 'closed' ORDER BY name, id").fetch_all(pool).await?;
    let mut tx = pool.begin().await?;
    for (name, address, seen, roles) in STAFF {
        let made = sqlx::query(
            "INSERT INTO platform.staff_user (id, email, name, last_sign_in_at, invited_to) VALUES ($1, $2, $3, now() - make_interval(hours => $4), CASE WHEN $4 IS NULL THEN 'password' END)
             ON CONFLICT (lower(email)) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(format!("{address}@tidewater.example.com"))
        .bind(name)
        .bind(seen)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if made == 0 {
            continue;
        }
        for (role, at) in *roles {
            let at: Option<Vec<Uuid>> = at.map(|at| at.iter().filter_map(|n| clubs.get(*n).copied()).collect());
            if at.as_ref().is_some_and(Vec::is_empty) {
                continue;
            }
            sqlx::query("INSERT INTO platform.role_grant (staff_user_id, role_id, clubs) SELECT u.id, r.id, $3 FROM platform.staff_user u, platform.role r WHERE u.email = $1 AND r.name = $2")
                .bind(format!("{address}@tidewater.example.com"))
                .bind(role)
                .bind(at)
                .execute(&mut *tx)
                .await?;
        }
    }
    let (there,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM platform.api_key WHERE name = 'Website')").fetch_one(&mut *tx).await?;
    if !there {
        let by = json!({ "kind": "command", "name": "Command line" });
        for (name, permissions, used) in
            [("Website", vec!["content.read", "schedule.read"], Some(2)), ("Accounting", vec!["billing.read", "memberships.read"], None)]
        {
            let permissions: Vec<String> = permissions.into_iter().map(String::from).collect();
            // The key itself is thrown away, so nothing can use it.
            let (id, _) = auth::make_key(&mut tx, name, &permissions, None, auth::a_year_if_needed(&permissions), &by).await?;
            sqlx::query("UPDATE platform.api_key SET last_used_at = now() - make_interval(hours => $2) WHERE id = $1")
                .bind(id)
                .bind(used)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// The coach signs in as the one who teaches in the demo's timetable.
pub async fn coach(pool: &PgPool) -> Result<()> {
    sqlx::query("UPDATE bookings.instructor i SET staff_user_id = u.id FROM platform.staff_user u WHERE i.staff_user_id IS NULL AND i.name = u.name AND u.email = 'priya.santoro@tidewater.example.com'")
        .execute(pool)
        .await?;
    let words = "I teach Boxing Basics. You can come if you have never boxed before. Tell me before class if something hurts, and we find another way.";
    sqlx::query("UPDATE bookings.instructor SET member_text = $1, adult = true, agreed_text = $1, members_agreed_at = now() WHERE name = 'Priya Santoro' AND staff_user_id IS NOT NULL AND member_text IS NULL")
        .bind(words)
        .execute(pool)
        .await?;
    Ok(())
}
