//! Two invented people with a row in every table there is.

use harbor::app::App;
use harbor::privacy::held;
use serde_json::Value;
use uuid::Uuid;

/// A word that is in every column about one person, and in nothing else.
pub const ADA: &str = "zqada";
/// The same for somebody else.
pub const BEN: &str = "zqben";
pub const CLUB: &str = "wyclub";

/// Fills every table for two people, whatever the tables are, and puts a file wherever a row says there is one.
pub async fn filled(app: &App) -> [Uuid; 2] {
    held::write_down(&app.pool).await.unwrap();
    sqlx::raw_sql(include_str!("fill.sql")).execute(&app.pool).await.unwrap();
    let about: Vec<&str> = held::all().filter(|h| h.is_about_a_person()).map(|h| h.table).collect();
    let special: Value = serde_json::from_str(include_str!("special.json")).unwrap();
    for word in [ADA, BEN] {
        let failed: Vec<String> = sqlx::query_scalar("SELECT unnest(filled.fill($1, $2, $3, $4))")
            .bind(word)
            .bind(CLUB)
            .bind(&about)
            .bind(&special)
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert!(failed.is_empty(), "say in tests/common/special.json what these need:\n{}", failed.join("\n"));
        for key in [format!("photos/{word}.jpg"), format!("documents/{word}.pdf"), format!("documents/{word}-added.pdf"), format!("exports/{word}.zip")] {
            app.files.put(&key, word.as_bytes().to_vec()).await.unwrap();
        }
    }
    let id = async |word: &str| sqlx::query_scalar("SELECT filled.key('people.person', $1)").bind(word).fetch_one(&app.pool).await.unwrap();
    [id(ADA).await, id(BEN).await]
}

/// Gives one of them a name and contact details of their own, wherever Harbor keeps those. After it they are not found
/// by the word any more, so what is found is a name.
pub async fn named(app: &App, word: &str, first: &str, last: &str) {
    sqlx::raw_sql(include_str!("named.sql")).execute(&app.pool).await.unwrap();
    sqlx::query("SELECT filled.name($1, $2, $3)").bind(word).bind(first).bind(last).execute(&app.pool).await.unwrap();
}
